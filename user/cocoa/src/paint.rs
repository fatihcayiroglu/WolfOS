//! Painting: how much of each pixel a path covers, colours and runs of colours,
//! and a picture they come into.
//!
//! Colours are 0xAARRGGBB, in pictures with the other three already made less
//! by the first. A picture's first row is its upper one, and so are the places
//! here: whoever counts from below turns them first.

use alloc::{rc::Rc, vec, vec::Vec};

use crate::{
    path::Path,
    shape::{Matrix, Point},
};

/// A part of a picture, in whole pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Area {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }
    pub fn common(&self, other: &Self) -> Self {
        let (left, top) = (self.left.max(other.left), self.top.max(other.top));
        Self { left, top, right: self.right.min(other.right).max(left), bottom: self.bottom.min(other.bottom).max(top) }
    }
    pub fn width(&self) -> usize {
        self.right.saturating_sub(self.left).max(0) as usize
    }
    pub fn height(&self) -> usize {
        self.bottom.saturating_sub(self.top).max(0) as usize
    }
    pub fn is_empty(&self) -> bool {
        self.width() == 0 || self.height() == 0
    }
}

/// How much of each pixel of an area is covered; nothing beside it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub area: Area,
    pub covers: Vec<u8>,
}
impl Mask {
    pub fn all(area: Area) -> Self {
        Self { area, covers: vec![255; area.width() * area.height()] }
    }
    pub fn at(&self, x: i32, y: i32) -> u8 {
        let a = &self.area;
        if x < a.left || x >= a.right || y < a.top || y >= a.bottom {
            return 0;
        }
        self.covers[(y - a.top) as usize * a.width() + (x - a.left) as usize]
    }
    /// Only what lies in both.
    pub fn and(&self, other: &Self) -> Self {
        let area = self.area.common(&other.area);
        let covers = (area.top..area.bottom).flat_map(|y| (area.left..area.right).map(move |x| part(self.at(x, y).into(), other.at(x, y).into()) as u8)).collect();
        Self { area, covers }
    }
}
/// Where a picture may be painted: in an area, and there only as much as a
/// mask has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clip {
    pub area: Area,
    pub mask: Option<Rc<Mask>>,
}
impl Clip {
    pub const fn new(area: Area) -> Self {
        Self { area, mask: None }
    }
    /// Only where that is too. Whole pixels need no mask.
    pub fn and(&self, mask: Mask) -> Self {
        let area = self.area.common(&mask.area);
        if self.mask.is_none() && (area.top..area.bottom).all(|y| (area.left..area.right).all(|x| mask.at(x, y) == 255)) {
            return Self::new(area);
        }
        let mask = if let Some(old) = &self.mask { old.and(&mask) } else { mask };
        Self { area: area.common(&mask.area), mask: Some(Rc::new(mask)) }
    }
}
/// `a` times `b`, where 255 is 1.
const fn part(a: u32, b: u32) -> u32 {
    let n = a * b + 128;
    (n + (n >> 8)) >> 8
}

/// Lines each pixel row is looked at in.
const LINES: i32 = 8;

struct Edge {
    top: f64,
    bottom: f64,
    /// Where it is at 0, and how far it goes to the side with each row.
    x: f64,
    by: f64,
    way: i32,
}

/// How much of the pixels of `area` a path covers. What it goes around an even
/// number of times is not inside if `odd`; otherwise once each way is none.
pub fn cover(path: &Path, odd: bool, area: Area) -> Mask {
    let far = f64::from(1 << 24);
    let mut edges = Vec::new();
    let (mut left, mut right, mut top, mut bottom) = (far, -far, far, -far);
    for run in path.runs(0.02) {
        let points = &run.points;
        for n in 0..points.len() {
            let [a, b] = [points[n], points[(n + 1) % points.len()]].map(|p| Point { x: p.x.clamp(-far, far), y: p.y.clamp(-far, far) });
            left = left.min(a.x);
            right = right.max(a.x);
            top = top.min(a.y);
            bottom = bottom.max(a.y);
            if a.y != b.y {
                let by = (b.x - a.x) / (b.y - a.y);
                edges.push(Edge { top: a.y.min(b.y), bottom: a.y.max(b.y), x: a.x - by * a.y, by, way: if a.y < b.y { 1 } else { -1 } });
            }
        }
    }
    if edges.is_empty() {
        return Mask { area: Area { right: area.left, bottom: area.top, ..area }, covers: Vec::new() };
    }
    let around = Area::new(libm::floor(left) as i32, libm::floor(top) as i32, libm::ceil(right) as i32, libm::ceil(bottom) as i32);
    let area = area.common(&around);
    let width = area.width();
    let mut covers = vec![0; width * area.height()];
    edges.sort_by(|a, b| a.top.total_cmp(&b.top));
    let (mut next, mut live) = (0, Vec::<usize>::new());
    // How much more is covered from each pixel on, and in it alone.
    let mut more = vec![0f32; width + 2];
    let mut cross: Vec<(f64, i32)> = Vec::new();
    for (row, out) in covers.chunks_exact_mut(width.max(1)).enumerate() {
        let y = f64::from(area.top) + row as f64;
        while next < edges.len() && edges[next].top < y + 1. {
            live.push(next);
            next += 1;
        }
        live.retain(|&n| edges[n].bottom > y);
        if live.is_empty() {
            continue;
        }
        more.fill(0.);
        for line in 0..LINES {
            let y = y + (f64::from(line) + 0.5) / f64::from(LINES);
            cross.clear();
            cross.extend(live.iter().map(|&n| &edges[n]).filter(|e| e.top <= y && y < e.bottom).map(|e| ((e.x + e.by * y - f64::from(area.left)).clamp(0., width as f64), e.way)));
            cross.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut turns, mut from) = (0, 0.);
            for &(x, way) in &cross {
                let before = if odd { turns & 1 != 0 } else { turns != 0 };
                turns += way;
                let now = if odd { turns & 1 != 0 } else { turns != 0 };
                match (before, now) {
                    (false, true) => from = x,
                    (true, false) => {
                        edge_at(&mut more, from, 1.);
                        edge_at(&mut more, x, -1.);
                    }
                    _ => {}
                }
            }
        }
        let mut sum = 0.;
        for (out, more) in out.iter_mut().zip(&more) {
            sum += more;
            *out = (sum * 255. / LINES as f32 + 0.5).clamp(0., 255.) as u8;
        }
    }
    Mask { area, covers }
}
/// Everything to the right of `x` is covered by `by` more.
fn edge_at(more: &mut [f32], x: f64, by: f32) {
    let whole = x as usize;
    let inside = (x - whole as f64) as f32;
    more[whole] += by * (1. - inside);
    more[whole + 1] += by * inside;
}

/// A colour that is not made less by how much it covers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Colour {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}
impl Colour {
    pub const fn new(red: f64, green: f64, blue: f64, alpha: f64) -> Self {
        Self { red, green, blue, alpha }
    }
    /// From 0xRRGGBB.
    pub const fn of(rgb: u32) -> Self {
        Self::new((rgb >> 16 & 255) as f64 / 255., (rgb >> 8 & 255) as f64 / 255., (rgb & 255) as f64 / 255., 1.)
    }
    pub fn pixel(&self) -> u32 {
        let alpha = self.alpha.clamp(0., 1.);
        let one = |n: f64| (n.clamp(0., 1.) * alpha * 255. + 0.5) as u32;
        ((alpha * 255. + 0.5) as u32) << 24 | one(self.red) << 16 | one(self.green) << 8 | one(self.blue)
    }
    pub fn mixed(&self, other: &Self, by: f64) -> Self {
        let one = |a: f64, b: f64| a + (b - a) * by;
        Self::new(one(self.red, other.red), one(self.green, other.green), one(self.blue, other.blue), one(self.alpha, other.alpha))
    }
}

/// Colours that go over into each other, each at its place from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Colours(pub Vec<(f64, Colour)>);
impl Colours {
    fn at(&self, place: f64) -> Colour {
        let next = self.0.partition_point(|one| one.0 <= place);
        match (next.checked_sub(1).map(|n| self.0[n]), self.0.get(next)) {
            (Some(a), Some(b)) => a.1.mixed(&b.1, (place - a.0) / (b.0 - a.0)),
            (Some(a), None) => a.1,
            (None, Some(b)) => b.1,
            (None, None) => Colour::default(),
        }
    }
    /// All of them, so that not each pixel has to look.
    fn table(&self) -> [u32; 256] {
        core::array::from_fn(|n| self.at(n as f64 / 255.).pixel())
    }
}
/// Where the colours go: along a line, or from one circle to another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Line(Point, Point),
    Circles(Point, f64, Point, f64),
}
impl Way {
    /// How far on its way a place is; none if it is never there. Beyond its
    /// begin and its end only if it goes on there.
    fn at(&self, p: Point, on: (bool, bool)) -> Option<f64> {
        let good = |t: f64| (t.is_finite() && (t >= 0. || on.0) && (t <= 1. || on.1)).then_some(t);
        match *self {
            Self::Line(a, b) => {
                let (x, y) = (b.x - a.x, b.y - a.y);
                good(((p.x - a.x) * x + (p.y - a.y) * y) / (x * x + y * y))
            }
            Self::Circles(a, from, b, to) => {
                // The largest t whose circle goes through the place.
                let (x, y, r) = (b.x - a.x, b.y - a.y, to - from);
                let (px, py) = (p.x - a.x, p.y - a.y);
                let (q, half, c) = (x * x + y * y - r * r, px * x + py * y + from * r, px * px + py * py - from * from);
                let fine = |t: f64| good(t).filter(|t| from + t * r >= 0.);
                if q.abs() < 1e-12 {
                    return fine(c / (2. * half));
                }
                let root = libm::sqrt(half * half - q * c);
                let (one, two) = ((half + root) / q, (half - root) / q);
                fine(one.max(two)).or_else(|| fine(one.min(two)))
            }
        }
    }
}

/// What a path is filled with.
pub enum Paint<'a> {
    /// Already made less by how much it covers, as [`Colour::pixel`] has it.
    Plain(u32),
    /// `back` says where a pixel is for `way`.
    Colours { colours: &'a Colours, way: Way, on: (bool, bool), back: Matrix },
    /// Another picture, `back` says which of its pixels.
    Picture { from: &'a Canvas, back: Matrix },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}
/// One over another, both made less by their own alpha.
fn over(new: u32, old: u32, covers: u32) -> u32 {
    let new = if covers == 255 { new } else { times(new, covers) };
    let left = 255 - (new >> 24);
    if left == 0 { new } else { new + times(old, left) }
}
/// All four parts of a pixel made less.
fn times(pixel: u32, by: u32) -> u32 {
    let two = |n: u32| {
        let n = (n & 0x00ff_00ff) * by + 0x0080_0080;
        (n + (n >> 8 & 0x00ff_00ff)) >> 8 & 0x00ff_00ff
    };
    two(pixel) | two(pixel >> 8) << 8
}

/// Each of a row becomes the mean of itself and of `step` on both of its sides.
fn spread(row: &mut [u32], next: usize, line: &mut [u32], step: usize) {
    for (n, one) in line.iter_mut().enumerate() {
        *one = row[n * next];
    }
    let (count, all) = (line.len(), 2 * step as u32 + 1);
    let mut sum: u32 = line[..step.min(count)].iter().sum();
    for n in 0..count {
        sum += line.get(n + step).copied().unwrap_or(0);
        row[n * next] = (sum + all / 2) / all;
        sum -= if n >= step { line[n - step] } else { 0 };
    }
}

impl Canvas {
    /// None if there is no room, or nobody needs that much.
    pub fn new(width: usize, height: usize) -> Option<Self> {
        let count = width.checked_mul(height).filter(|&n| n <= 1 << 26)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).ok()?;
        pixels.resize(count, 0);
        Some(Self { width, height, pixels })
    }
    pub fn area(&self) -> Area {
        Area::new(0, 0, self.width as i32, self.height as i32)
    }
    /// Put a paint where a mask is, and where the clip lets it, `alpha` of 255.
    pub fn fill(&mut self, mask: &Mask, clip: &Clip, paint: &Paint, alpha: u32) {
        let mut area = mask.area.common(&self.area()).common(&clip.area);
        if let Some(clip) = &clip.mask {
            area = area.common(&clip.area);
        }
        if area.is_empty() || alpha == 0 {
            return;
        }
        let table = if let Paint::Colours { colours, .. } = paint { Some(colours.table()) } else { None };
        let width = area.width();
        for y in area.top..area.bottom {
            let from = (y - mask.area.top) as usize * mask.area.width() + (area.left - mask.area.left) as usize;
            let covers = &mask.covers[from..from + width];
            let clip = clip.mask.as_ref().map(|clip| {
                let from = (y - clip.area.top) as usize * clip.area.width() + (area.left - clip.area.left) as usize;
                &clip.covers[from..from + width]
            });
            let from = y as usize * self.width + area.left as usize;
            let row = &mut self.pixels[from..from + width];
            for (n, (out, &covers)) in row.iter_mut().zip(covers).enumerate() {
                let mut covers = u32::from(covers);
                if let Some(clip) = clip {
                    covers = part(covers, clip[n].into());
                }
                if alpha != 255 {
                    covers = part(covers, alpha);
                }
                if covers == 0 {
                    continue;
                }
                let middle = Point { x: f64::from(area.left) + n as f64 + 0.5, y: f64::from(y) + 0.5 };
                let new = match paint {
                    Paint::Plain(colour) => *colour,
                    Paint::Colours { way, on, back, .. } => {
                        let Some((at, table)) = way.at(back.of(middle), *on).zip(table.as_ref()) else { continue };
                        table[(at.clamp(0., 1.) * 255. + 0.5) as usize]
                    }
                    Paint::Picture { from, back } => from.near(back.of(middle)),
                };
                *out = over(new, *out, covers);
            }
        }
    }
    /// What was painted in an area, as one colour and with soft edges: `far` is
    /// about how many pixels they go on. It says where the picture's first pixel is.
    pub fn shade(&self, area: Area, colour: Colour, far: f64) -> Option<(Area, Self)> {
        let area = area.common(&self.area());
        if area.is_empty() {
            return None;
        }
        // Three times the mean of a few pixels is nearly how light spreads.
        let step = libm::ceil(far.clamp(0., 200.) / 4.) as i32;
        let room = Area::new(area.left - 3 * step, area.top - 3 * step, area.right + 3 * step, area.bottom + 3 * step);
        let (width, height) = (room.width(), room.height());
        let mut all = Self::new(width, height)?;
        for y in area.top..area.bottom {
            for x in area.left..area.right {
                all.pixels[(y - room.top) as usize * width + (x - room.left) as usize] = (self.pixels[y as usize * self.width + x as usize] >> 24) << 8;
            }
        }
        if step > 0 {
            let mut line = vec![0; width.max(height)];
            for _ in 0..3 {
                for y in 0..height {
                    spread(&mut all.pixels[y * width..], 1, &mut line[..width], step as usize);
                }
                for x in 0..width {
                    spread(&mut all.pixels[x..], width, &mut line[..height], step as usize);
                }
            }
        }
        let pixel = colour.pixel();
        for one in &mut all.pixels {
            *one = times(pixel, (*one + 128) >> 8);
        }
        Some((room, all))
    }
    /// The colour of a place between pixels: of the four around it.
    fn near(&self, p: Point) -> u32 {
        let (x, y) = (p.x - 0.5, p.y - 0.5);
        if !(x > -1. && y > -1. && x < self.width as f64 && y < self.height as f64) {
            return 0;
        }
        let (left, top) = (libm::floor(x), libm::floor(y));
        let (right, below) = (((x - left) * 256.) as u32, ((y - top) * 256.) as u32);
        let at = |by: i64, down: i64| {
            // Its edges reach on: the path says where it ends.
            let (x, y) = ((left as i64 + by).clamp(0, self.width as i64 - 1), (top as i64 + down).clamp(0, self.height as i64 - 1));
            self.pixels[y as usize * self.width + x as usize]
        };
        if right == 0 && below == 0 {
            return at(0, 0);
        }
        let parts = [(at(0, 0), (256 - right) * (256 - below)), (at(1, 0), right * (256 - below)), (at(0, 1), (256 - right) * below), (at(1, 1), right * below)];
        let one = |shift: u32| (parts.iter().map(|(pixel, by)| (pixel >> shift & 255) * by).sum::<u32>() + (1 << 15)) >> 16;
        one(24) << 24 | one(16) << 16 | one(8) << 8 | one(0)
    }
    /// All of a part becomes this, whatever was there.
    pub fn set(&mut self, area: Area, pixel: u32) {
        let area = area.common(&self.area());
        for y in area.top..area.bottom {
            let from = y as usize * self.width;
            self.pixels[from + area.left as usize..from + area.right as usize].fill(pixel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::Rect;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
        let mut path = Path::default();
        path.rect(Rect::new(x, y, w, h));
        path
    }
    const WHOLE: Area = Area::new(0, 0, 8, 8);

    #[test]
    fn edges_are_soft() {
        let mask = cover(&rect(1., 1.5, 2.25, 2.), false, WHOLE);
        assert_eq!(mask.area, Area::new(1, 1, 4, 4));
        assert_eq!(mask.covers, [128, 128, 32, 255, 255, 64, 128, 128, 32]);
        assert_eq!((mask.at(0, 2), mask.at(2, 2), mask.at(9, 9)), (0, 255, 0));
        // Outside, and nothing at all.
        assert!(cover(&rect(20., 20., 3., 3.), false, WHOLE).covers.is_empty());
        assert!(cover(&Path::default(), false, WHOLE).area.is_empty());
        assert!(cover(&rect(-1e30, -1e30, 2e30, 2e30), false, WHOLE).covers.iter().all(|&n| n == 255));
        // A circle's middle is full, and all of it is its area.
        let mut oval = Path::default();
        oval.oval(Rect::new(0.3, 0.3, 7.4, 7.4));
        let sum: f64 = cover(&oval, false, WHOLE).covers.iter().map(|&n| f64::from(n) / 255.).sum();
        assert!((sum - core::f64::consts::PI * 3.7 * 3.7).abs() < 0.5, "{sum}");
    }

    #[test]
    fn inside_is_counted() {
        let mut path = rect(0., 0., 8., 8.);
        path.rect(Rect::new(2., 2., 4., 4.));
        assert_eq!(cover(&path, false, WHOLE).at(3, 3), 255);
        assert_eq!(cover(&path, true, WHOLE).at(3, 3), 0);
        // The other way around it is a hole for both.
        path = rect(0., 0., 8., 8.);
        path.add(&rect(2., 2., 4., 4.), &Matrix { a: -1., tx: 8., ..Matrix::SAME });
        assert_eq!((cover(&path, false, WHOLE).at(3, 3), cover(&path, false, WHOLE).at(1, 1)), (0, 255));
    }

    #[test]
    fn colours_lie_over_each_other() {
        assert_eq!(Colour::of(0x123456).pixel(), 0xff12_3456);
        assert_eq!(Colour::new(1., 0., 0., 0.5).pixel(), 0x8080_0000);
        assert_eq!(over(0x8080_0000, 0xff00_00ff, 255), 0xff80_007f);
        assert_eq!(over(0xff12_3456, 5, 255), 0xff12_3456);
        assert_eq!(over(0xffff_ffff, 0xff00_0000, 128), 0xff80_8080);
        assert_eq!(over(0, 0x1234_5678, 255), 0x1234_5678);
        let mut canvas = Canvas::new(8, 8).unwrap();
        canvas.set(WHOLE, 0xffff_ffff);
        let clip = Clip::new(WHOLE).and(cover(&rect(0., 0., 4., 8.), false, WHOLE));
        assert!(clip.mask.is_none() && clip.area == Area::new(0, 0, 4, 8), "{clip:?}");
        let half = clip.and(cover(&rect(0., 0., 3.5, 8.), false, WHOLE));
        assert_eq!(half.mask.unwrap().at(3, 3), 128);
        canvas.fill(&cover(&rect(2., 2., 4., 4.), false, WHOLE), &clip, &Paint::Plain(0xff00_0000), 255);
        assert_eq!([canvas.pixels[2 * 8 + 2], canvas.pixels[2 * 8 + 3], canvas.pixels[2 * 8 + 4], canvas.pixels[0]], [0xff00_0000, 0xff00_0000, u32::MAX, u32::MAX]);
        assert_eq!(Mask::all(clip.area).and(&Mask::all(Area::new(3, 0, 9, 1))).covers, [255]);
        assert!(Canvas::new(1 << 20, 1 << 20).is_none());
    }

    #[test]
    fn colours_go_over() {
        let colours = Colours(vec![(0., Colour::of(0)), (1., Colour::of(0xffffff))]);
        let p = |x, y| Point { x, y };
        let draw = |way, on| {
            let mut canvas = Canvas::new(8, 8).unwrap();
            canvas.fill(&Mask::all(WHOLE), &Clip::new(WHOLE), &Paint::Colours { colours: &colours, way, on, back: Matrix::SAME }, 255);
            canvas
        };
        let line = draw(Way::Line(p(2., 0.), p(6., 0.)), (false, true));
        assert_eq!((line.pixels[1], line.pixels[7]), (0, 0xffff_ffff));
        assert!(line.pixels[3] < line.pixels[4] && line.pixels[2] == line.pixels[8 * 7 + 2]);
        let ring = draw(Way::Circles(p(4., 4.), 0., p(4., 4.), 3.), (true, false));
        assert_eq!(ring.pixels[0], 0);
        assert!(ring.pixels[3 * 8 + 3] < ring.pixels[3 * 8 + 1] && ring.pixels[3 * 8 + 1] == ring.pixels[4 * 8 + 6]);
        // Neither a line nor circles with nothing between.
        for way in [Way::Line(p(1., 1.), p(1., 1.)), Way::Circles(p(1., 1.), 2., p(1., 1.), 2.), Way::Circles(p(0., 0.), 1., p(1., 0.), 2.)] {
            draw(way, (true, true));
        }
    }

    #[test]
    fn shades_are_soft() {
        let mut canvas = Canvas::new(40, 40).unwrap();
        canvas.set(Area::new(10, 10, 30, 30), 0xff12_3456);
        let red = Colour::new(1., 0., 0., 0.5);
        // As hard as what they are of.
        let (at, hard) = canvas.shade(canvas.area(), red, 0.).unwrap();
        assert_eq!((at, hard.pixels[0], hard.pixels[10 * 40 + 10], hard.pixels[29 * 40 + 30]), (canvas.area(), 0, 0x8080_0000, 0));
        let (at, soft) = canvas.shade(Area::new(10, 10, 30, 30), red, 8.).unwrap();
        assert_eq!((at, soft.width), (Area::new(4, 4, 36, 36), 32));
        let alpha = |x: usize, y: usize| soft.pixels[y * 32 + x] >> 24;
        assert_eq!((alpha(16, 16), alpha(0, 0)), (0x80, 0));
        assert!((0..15).all(|x| alpha(x, 16) <= alpha(x + 1, 16)) && alpha(5, 16) > 0 && (alpha(5, 16) + alpha(6, 16)).abs_diff(0x80) <= 4);
        assert!(alpha(6, 16) == alpha(16, 6) && alpha(6, 16) == alpha(25, 16));
        assert!(canvas.shade(Area::new(50, 0, 60, 9), red, 8.).is_none());
    }

    #[test]
    fn pictures_are_put_anywhere() {
        let from = Canvas { width: 2, height: 1, pixels: vec![0xffff_0000, 0xff00_00ff] };
        let mut canvas = Canvas::new(8, 8).unwrap();
        // Twice as large, two to the right.
        let to = Matrix::scale(2., 2.).then(&Matrix::move_by(2., 0.));
        canvas.fill(&cover(&rect(2., 0., 4., 2.), false, WHOLE), &Clip::new(WHOLE), &Paint::Picture { from: &from, back: to.back().unwrap() }, 255);
        assert_eq!(canvas.pixels[1], 0);
        assert!(canvas.pixels[3] >> 16 & 255 > 0xb0 && canvas.pixels[4] & 255 > 0xb0);
        assert_eq!(from.near(Point { x: 0.5, y: 0.5 }), 0xffff_0000);
        assert_eq!(from.near(Point { x: f64::NAN, y: 0.5 }), 0);
    }
}
