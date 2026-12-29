//! Drawing as GDI does it, into anything that has pixels: areas made of
//! rectangles, shapes as rows of pixels, and the ways colours are combined.
//!
//! A colour is 0x00RRGGBB; the byte above it is carried along where a picture
//! has it.

use alloc::{vec, vec::Vec};

/// Left and top are in it, right and bottom are not: a RECT.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Place {
    pub const ALL: Self = Self::new(-0x800_0000, -0x800_0000, 0x800_0000, 0x800_0000);
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }
    pub const fn sized(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self { left, top, right: left.saturating_add(width), bottom: top.saturating_add(height) }
    }
    pub const fn width(&self) -> i32 {
        self.right.saturating_sub(self.left)
    }
    pub const fn height(&self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
    pub const fn holds(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    pub fn common(&self, other: &Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
    /// The smallest that holds both.
    pub fn around(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
    pub const fn moved(&self, x: i32, y: i32) -> Self {
        Self {
            left: self.left.saturating_add(x),
            top: self.top.saturating_add(y),
            right: self.right.saturating_add(x),
            bottom: self.bottom.saturating_add(y),
        }
    }
    pub const fn grown(&self, x: i32, y: i32) -> Self {
        Self { left: self.left - x, top: self.top - y, right: self.right + x, bottom: self.bottom + y }
    }
    /// The right way around, whichever two corners it was given.
    pub fn ordered(&self) -> Self {
        Self {
            left: self.left.min(self.right),
            top: self.top.min(self.bottom),
            right: self.left.max(self.right),
            bottom: self.top.max(self.bottom),
        }
    }
}

/// An area of any shape: places of which no two have a pixel in common.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    pub places: Vec<Place>,
}

impl Region {
    pub const fn none() -> Self {
        Self { places: Vec::new() }
    }
    pub fn of(place: Place) -> Self {
        Self { places: if place.is_empty() { Vec::new() } else { vec![place] } }
    }
    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }
    pub fn holds(&self, x: i32, y: i32) -> bool {
        self.places.iter().any(|p| p.holds(x, y))
    }
    pub fn bounds(&self) -> Place {
        self.places.iter().fold(Place::default(), |all, p| all.around(p))
    }
    pub fn moved(&self, x: i32, y: i32) -> Self {
        Self { places: self.places.iter().map(|p| p.moved(x, y)).collect() }
    }
    pub fn within(&self, place: &Place) -> Self {
        Self { places: self.places.iter().map(|p| p.common(place)).filter(|p| !p.is_empty()).collect() }
    }
    pub fn common(&self, other: &Self) -> Self {
        Self { places: other.places.iter().flat_map(|p| self.within(p).places).collect() }
    }
    pub fn without(&self, place: &Place) -> Self {
        let mut places = Vec::with_capacity(self.places.len() + 3);
        for p in &self.places {
            let c = p.common(place);
            if c.is_empty() {
                places.push(*p);
                continue;
            }
            // Above, left, right and below what is taken away.
            let parts = [
                Place { bottom: c.top, ..*p },
                Place { left: p.left, top: c.top, right: c.left, bottom: c.bottom },
                Place { left: c.right, top: c.top, right: p.right, bottom: c.bottom },
                Place { top: c.bottom, ..*p },
            ];
            places.extend(parts.into_iter().filter(|p| !p.is_empty()));
        }
        Self { places }.joined()
    }
    pub fn less(&self, other: &Self) -> Self {
        other.places.iter().fold(self.clone(), |left, p| left.without(p))
    }
    pub fn with(&self, other: &Self) -> Self {
        let mut all = self.less(other);
        all.places.extend(&other.places);
        all.joined()
    }
    /// What is in one of both only.
    pub fn either(&self, other: &Self) -> Self {
        self.less(other).with(&other.less(self))
    }
    /// Fewer places for the same area, where two are beside each other.
    fn joined(mut self) -> Self {
        let mut n = 0;
        while n < self.places.len() {
            let p = self.places[n];
            let beside = |q: &Place| {
                (p.top == q.top && p.bottom == q.bottom && (p.right == q.left || q.right == p.left))
                    || (p.left == q.left && p.right == q.right && (p.bottom == q.top || q.bottom == p.top))
            };
            match self.places.iter().position(beside) {
                Some(m) => {
                    self.places[n] = p.around(&self.places[m]);
                    self.places.swap_remove(m);
                    n = 0;
                }
                None => n += 1,
            }
        }
        self
    }
    /// The same area whatever its places are.
    pub fn same(&self, other: &Self) -> bool {
        self.less(other).is_empty() && other.less(self).is_empty()
    }
    /// From rows of pixels.
    pub fn from_rows(rows: impl FnOnce(&mut dyn FnMut(i32, i32, i32))) -> Self {
        let mut places: Vec<Place> = Vec::new();
        rows(&mut |y, from, to| {
            if from >= to {
                return;
            }
            // Most rows are like the one above.
            match places.iter_mut().rev().take(4).find(|p| p.bottom == y && p.left == from && p.right == to) {
                Some(p) => p.bottom += 1,
                None => places.push(Place::new(from, y, to, y + 1)),
            }
        });
        Self { places }
    }
}

/// Something with pixels. Places outside are not asked for.
pub trait Pixels {
    fn size(&self) -> (i32, i32);
    fn get(&self, x: i32, y: i32) -> u32;
    fn set(&mut self, x: i32, y: i32, colour: u32);
    fn fill(&mut self, y: i32, from: i32, to: i32, colour: u32) {
        (from..to).for_each(|x| self.set(x, y, colour));
    }
    fn bounds(&self) -> Place {
        let (width, height) = self.size();
        Place::new(0, 0, width, height)
    }
}

/// A picture in memory, row by row from the top.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u32>,
}

impl Picture {
    /// None if there is no memory for it.
    pub fn new(width: i32, height: i32) -> Option<Self> {
        let count = usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).ok()?;
        pixels.resize(count, 0);
        Some(Self { width, height, pixels })
    }
    fn place(&self, x: i32, y: i32) -> usize {
        y as usize * self.width as usize + x as usize
    }
}
impl Pixels for Picture {
    fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }
    fn get(&self, x: i32, y: i32) -> u32 {
        self.pixels[self.place(x, y)]
    }
    fn set(&mut self, x: i32, y: i32, colour: u32) {
        let at = self.place(x, y);
        self.pixels[at] = colour;
    }
    fn fill(&mut self, y: i32, from: i32, to: i32, colour: u32) {
        let row = self.place(0, y);
        self.pixels[row + from as usize..row + to as usize].fill(colour);
    }
}

/// What a shape is filled with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Brush {
    None,
    Solid(u32),
    /// Repeated from (`x`, `y`) on.
    Tiles { picture: Picture, x: i32, y: i32 },
}

impl Brush {
    pub fn at(&self, x: i32, y: i32) -> u32 {
        match self {
            Self::None => 0,
            Self::Solid(colour) => *colour,
            Self::Tiles { picture, x: left, y: top } => {
                picture.get((x - left).rem_euclid(picture.width.max(1)), (y - top).rem_euclid(picture.height.max(1)))
            }
        }
    }
}

/// The drawing mode of pens and brushes (R2_*, 1 to 16) as an operation on
/// pattern and destination, in the form `combined` takes.
pub const fn mode(rop2: u32) -> u8 {
    // Bit 0 of R2_* - 1 is for pattern 0 and destination 0, bit 1 for 0 and 1.
    let table = (rop2.wrapping_sub(1) & 15) as u8;
    let (p0, p1) = (table & 3, table >> 2);
    // The source, bit 1 of the index, does not matter.
    p0 | p0 << 2 | p1 << 4 | p1 << 6
}
pub const COPY_PATTERN: u8 = 0xf0;
pub const COPY_SOURCE: u8 = 0xcc;

/// The raster operation `code`: its bits say what comes of each three bits of
/// pattern, source and destination.
pub fn combined(code: u8, pattern: u32, source: u32, there: u32) -> u32 {
    match code {
        COPY_SOURCE => source,
        COPY_PATTERN => pattern,
        _ => {
            let bit = |n: u8, value: u32| if n != 0 { value } else { !value };
            let all = (0..8).filter(|n| code >> n & 1 != 0);
            all.fold(0, |sum, n| sum | (bit(n & 4, pattern) & bit(n & 2, source) & bit(n & 1, there))) & 0xff_ffff
        }
    }
}
/// Whether an operation looks at the source, or at what is there.
pub const fn needs_source(code: u8) -> bool {
    (code >> 2 ^ code) & 0x33 != 0
}
pub const fn needs_there(code: u8) -> bool {
    (code >> 1 ^ code) & 0x55 != 0
}

/// Where and how something is drawn.
pub struct Painter<'a> {
    pub on: &'a mut dyn Pixels,
    pub clip: &'a Region,
    pub code: u8,
}

impl Painter<'_> {
    /// One row of a shape.
    pub fn row(&mut self, y: i32, from: i32, to: i32, brush: &Brush) {
        if matches!(brush, Brush::None) {
            return;
        }
        let whole = self.on.bounds();
        for p in &self.clip.places {
            if y < p.top || y >= p.bottom || y < 0 || y >= whole.bottom {
                continue;
            }
            let (from, to) = (from.max(p.left).max(0), to.min(p.right).min(whole.right));
            if from >= to {
                continue;
            }
            match brush {
                Brush::Solid(colour) if !needs_there(self.code) => {
                    self.on.fill(y, from, to, combined(self.code, *colour, 0, 0));
                }
                _ => {
                    for x in from..to {
                        let there = self.on.get(x, y);
                        self.on.set(x, y, combined(self.code, brush.at(x, y), 0, there));
                    }
                }
            }
        }
    }
    pub fn fill(&mut self, place: Place, brush: &Brush) {
        let place = place.common(&self.clip.bounds()).common(&self.on.bounds());
        (place.top..place.bottom).for_each(|y| self.row(y, place.left, place.right, brush));
    }
    pub fn shape(&mut self, brush: &Brush, rows: impl FnOnce(&mut dyn FnMut(i32, i32, i32))) {
        rows(&mut |y, from, to| self.row(y, from, to, brush));
    }
    /// A mask of how much of each pixel is covered, in 255ths, in one colour.
    pub fn mask(&mut self, x: i32, y: i32, width: i32, mask: &[u8], colour: u32) {
        let whole = self.on.bounds();
        for (row, line) in (y..).zip(mask.chunks_exact(width.max(1) as usize)) {
            for p in self.clip.places.iter().filter(|p| (p.top.max(0)..p.bottom.min(whole.bottom)).contains(&row)) {
                for at in x.max(p.left).max(0)..(x + width).min(p.right).min(whole.right) {
                    match line[(at - x) as usize] {
                        0 => {}
                        255 => self.on.set(at, row, colour),
                        cover => {
                            let there = self.on.get(at, row);
                            self.on.set(at, row, mixed(colour, there, cover.into()));
                        }
                    }
                }
            }
        }
    }
    /// Part of a picture over a place, larger, smaller or turned over; `pick`
    /// says what is drawn for a colour of it, and none for what is left out.
    pub fn picture(&mut self, to: Place, from: &dyn Pixels, part: Place, brush: &Brush, pick: &dyn Fn(u32, u32) -> Option<u32>) {
        let (width, height) = (to.width(), to.height());
        if width == 0 || height == 0 {
            return;
        }
        let target = to.ordered().common(&self.on.bounds()).common(&self.clip.bounds());
        let source = from.bounds();
        // The pixel in the middle of what one covers.
        let along = |at: i32, start: i32, size: i32, first: i32, count: i32| {
            let (at, size, first, count) = (i64::from(at - start), i64::from(size), i64::from(first), i64::from(count));
            let at = if size < 0 { at + 1 } else { at };
            (first + if count == size { at } else { (2 * at + size.signum()) * count.abs() / (2 * size) * count.signum() }) as i32
        };
        let plain = width == part.width() && height == part.height();
        for y in target.top..target.bottom {
            let sy = if plain { y - to.top + part.top } else { along(y, to.top, height, part.top, part.height()) };
            for x in target.left..target.right {
                if self.clip.places.len() != 1 && !self.clip.holds(x, y) {
                    continue;
                }
                let sx = if plain { x - to.left + part.left } else { along(x, to.left, width, part.left, part.width()) };
                let colour = if source.holds(sx, sy) { from.get(sx, sy) } else { 0 };
                let there = if needs_there(self.code) || self.code == COPY_SOURCE { self.on.get(x, y) } else { 0 };
                if let Some(colour) = pick(colour, there) {
                    self.on.set(x, y, combined(self.code, brush.at(x, y), colour, there));
                }
            }
        }
    }
}

/// `cover` 255ths of one colour over another.
pub fn mixed(over: u32, under: u32, cover: u32) -> u32 {
    let part = |shift: u32| {
        let (over, under) = (over >> shift & 0xff, under >> shift & 0xff);
        (over * cover + under * (255 - cover) + 127) / 255 << shift
    };
    part(0) | part(8) | part(16)
}

// Shapes, as rows of pixels: y, first, and the one after the last.

type Rows<'a> = &'a mut dyn FnMut(i32, i32, i32);

fn square_root(of: i64) -> i64 {
    if of <= 0 {
        return 0;
    }
    let mut root = 1i64 << (64 - of.leading_zeros()).div_ceil(2);
    loop {
        let next = (root + of / root) / 2;
        if next >= root {
            return root;
        }
        root = next;
    }
}

/// How far row `y` of an ellipse in `size` is in from its left edge, or none.
fn ellipse_inset(width: i32, height: i32, y: i32) -> i32 {
    // In halves of pixels: x = a * sqrt(1 - (y / b)^2) from the middle.
    let (a, b, y) = (i64::from(width), i64::from(height), i64::from(2 * y + 1) - i64::from(height));
    let half = a * square_root((b * b - y * y) << 16) / b.max(1);
    // Rounded to whole pixels at both ends alike.
    (((a << 8) - half + 256) >> 9) as i32
}
/// An ellipse that just fits into `place`.
pub fn ellipse(place: Place, rows: Rows<'_>) {
    round_place(place, place.width(), place.height(), rows);
}
/// A place whose corners are quarters of an ellipse of this size.
pub fn round_place(place: Place, width: i32, height: i32, rows: Rows<'_>) {
    let (width, height) = (width.abs().min(place.width()), height.abs().min(place.height()));
    for y in 0..place.height() {
        let from_edge = y.min(place.height() - 1 - y);
        let inset = if from_edge < height / 2 || (height == place.height() && from_edge < (height + 1) / 2) {
            ellipse_inset(width, height, from_edge)
        } else {
            0
        };
        rows(place.top + y, place.left + inset, place.right - inset);
    }
}

pub type Point = (i32, i32);

/// The area inside closed lines. `winding`: whatever is gone around, or else
/// only what is gone around an odd number of times.
pub fn polygons(lines: &[Vec<Point>], winding: bool, rows: Rows<'_>) {
    let points = || lines.iter().flatten();
    let (Some(top), Some(bottom)) = (points().map(|p| p.1).min(), points().map(|p| p.1).max()) else { return };
    let mut crossings: Vec<(i32, i32)> = Vec::new();
    for y in top.max(-0x4000)..bottom.min(0x4000) {
        crossings.clear();
        for line in lines {
            for (n, &a) in line.iter().enumerate() {
                let b = line[(n + 1) % line.len()];
                let (from, to, way) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
                if y < from.1 || y >= to.1 {
                    continue;
                }
                // Where the line is in the middle of the row.
                let (dx, dy) = (i64::from(to.0 - from.0), i64::from(to.1 - from.1));
                let x = i64::from(from.0) + (dx * (2 * i64::from(y - from.1) + 1) + dy).div_euclid(2 * dy);
                crossings.push((x as i32, way));
            }
        }
        crossings.sort_unstable();
        let mut around = 0;
        for pair in crossings.windows(2) {
            around += if winding { pair[0].1 } else { 1 };
            if if winding { around != 0 } else { around % 2 != 0 } {
                rows(y, pair[0].0, pair[1].0);
            }
        }
    }
}

/// The points of a line one pixel wide, without the last.
pub fn thin_line(from: Point, to: Point, mut point: impl FnMut(i32, i32)) {
    let (dx, dy) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
    let (step_x, step_y) = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
    let long = dx.max(dy);
    let mut over = long / 2;
    let (mut x, mut y) = from;
    for _ in 0..long {
        point(x, y);
        if dx >= dy {
            x += step_x;
            over += dy;
            if over >= long {
                over -= long;
                y += step_y;
            }
        } else {
            y += step_y;
            over += dx;
            if over >= long {
                over -= long;
                x += step_x;
            }
        }
    }
}

/// A line `width` pixels wide with round ends.
pub fn wide_line(from: Point, to: Point, width: i32, rows: Rows<'_>) {
    let end = |p: Point| Place::sized(p.0 - width / 2, p.1 - width / 2, width, width);
    ellipse(end(from), rows);
    if from == to {
        return;
    }
    ellipse(end(to), rows);
    let (dx, dy) = (i64::from(to.0 - from.0), i64::from(to.1 - from.1));
    // Half the width across the line, in 256ths.
    let long = square_root((dx * dx + dy * dy) << 16).max(1);
    let across = |d: i64| d * i64::from(width) * 256 * 256 / (2 * long);
    let (ax, ay) = (across(-dy), across(dx));
    let corner = |p: Point, by: i64| {
        let round = |v: i32, d: i64| (((i64::from(v) << 8) + d * by + 128) >> 8) as i32;
        (round(p.0, ax), round(p.1, ay))
    };
    polygons(&[vec![corner(from, 1), corner(to, 1), corner(to, -1), corner(from, -1)]], true, rows);
}

/// A Bezier curve as points, after its first.
pub fn curve(from: Point, a: Point, b: Point, to: Point, mut point: impl FnMut(Point)) {
    let far = |p: Point, q: Point| (p.0 - q.0).abs() + (p.1 - q.1).abs();
    let steps = i64::from((far(from, a) + far(a, b) + far(b, to)) / 4).clamp(4, 200);
    for n in 1..=steps {
        let (t, u) = (n, steps - n);
        let part = |f: i32, a: i32, b: i32, e: i32| {
            let sum = i64::from(f) * u * u * u + 3 * i64::from(a) * u * u * t + 3 * i64::from(b) * u * t * t + i64::from(e) * t * t * t;
            let whole = steps * steps * steps;
            (2 * sum + whole).div_euclid(2 * whole) as i32
        };
        point((part(from.0, a.0, b.0, to.0), part(from.1, a.1, b.1, to.1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String;

    fn seen(picture: &Picture) -> Vec<String> {
        picture.pixels.chunks(picture.width as usize).map(|row| row.iter().map(|&p| if p == 0 { '.' } else { '#' }).collect()).collect()
    }
    fn drawn(width: i32, height: i32, does: impl FnOnce(&mut Painter<'_>)) -> Vec<String> {
        let mut picture = Picture::new(width, height).unwrap();
        does(&mut Painter { on: &mut picture, clip: &Region::of(Place::ALL), code: COPY_PATTERN });
        seen(&picture)
    }
    const INK: Brush = Brush::Solid(1);

    #[test]
    fn areas_are_added_and_taken_away() {
        let whole = Region::of(Place::new(0, 0, 10, 10));
        let hole = whole.without(&Place::new(3, 3, 6, 6));
        assert_eq!(hole.places.iter().map(|p| p.width() * p.height()).sum::<i32>(), 91);
        assert!(!hole.holds(4, 4) && hole.holds(2, 4) && hole.holds(6, 5) && !hole.holds(10, 0));
        assert_eq!(hole.with(&Region::of(Place::new(3, 3, 6, 6))).places, whole.places);
        let other = Region::of(Place::new(5, 5, 15, 15));
        let either = whole.either(&other);
        assert_eq!(either.places.iter().map(|p| p.width() * p.height()).sum::<i32>(), 150);
        assert!(either.common(&whole).same(&whole.less(&other)));
        assert_eq!(either.bounds(), Place::new(0, 0, 15, 15));
        assert!(whole.without(&Place::ALL).is_empty());
    }

    #[test]
    fn colours_are_combined_as_windows_counts() {
        // SRCINVERT, SRCAND, PATINVERT, DSTINVERT, BLACKNESS, WHITENESS, PATPAINT.
        let (p, s, d) = (0x0f0f0f, 0x3355aa, 0xff00f0);
        for (code, want) in [
            (0x66, s ^ d), (0x88, s & d), (0x5a, p ^ d), (0x55, !d & 0xff_ffff), (0, 0), (0xff, 0xff_ffff), (0xfb, (p | !s | d) & 0xff_ffff),
            (0xcc, s), (0xf0, p),
        ] {
            assert_eq!(combined(code, p, s, d), want, "{code:x}");
        }
        assert!(needs_source(0x66) && !needs_source(0x5a) && needs_there(0x5a) && !needs_there(0xf0) && !needs_there(0xcc));
        // R2_COPYPEN, R2_XORPEN, R2_NOT, R2_NOP, R2_BLACK, R2_WHITE, R2_MASKPEN.
        for (rop2, want) in [(13, p), (7, p ^ d), (6, !d & 0xff_ffff), (11, d), (1, 0), (16, 0xff_ffff), (9, p & d)] {
            assert_eq!(combined(mode(rop2), p, s, d), want, "{rop2}");
        }
    }

    #[test]
    fn shapes_are_even() {
        assert_eq!(drawn(7, 7, |p| p.shape(&INK, |rows| ellipse(Place::new(0, 0, 7, 7), rows))), [
            "..###..", ".#####.", "#######", "#######", "#######", ".#####.", "..###..",
        ]);
        assert_eq!(drawn(8, 4, |p| p.shape(&INK, |rows| round_place(Place::new(0, 0, 8, 4), 4, 4, rows))), [
            ".######.", "########", "########", ".######.",
        ]);
        let triangle = [vec![(0, 0), (6, 0), (0, 6)]];
        assert_eq!(drawn(6, 6, |p| p.shape(&INK, |rows| polygons(&triangle, false, rows))), [
            "######", "#####.", "####..", "###...", "##....", "#.....",
        ]);
        // Twice around: once is a hole, winding is none.
        let twice = [vec![(0, 0), (6, 0), (6, 6), (0, 6)], vec![(2, 2), (4, 2), (4, 4), (2, 4)]];
        assert_eq!(drawn(6, 6, |p| p.shape(&INK, |rows| polygons(&twice, false, rows)))[2], "##..##");
        assert_eq!(drawn(6, 6, |p| p.shape(&INK, |rows| polygons(&twice, true, rows)))[2], "######");
        assert_eq!(drawn(5, 3, |p| thin_line((0, 0), (4, 2), |x, y| p.row(y, x, x + 1, &INK))), ["#....", ".##..", "...#."]);
        assert_eq!(drawn(9, 5, |p| p.shape(&INK, |rows| wide_line((2, 2), (6, 2), 5, rows))), [
            ".#######.", "#########", "#########", "#########", ".#######.",
        ]);
        let mut last = (0, 0);
        curve((0, 0), (0, 10), (10, 10), (10, 0), |p| last = p);
        assert_eq!(last, (10, 0));
    }

    #[test]
    fn drawing_stays_in_its_area() {
        let clip = Region::of(Place::new(1, 1, 5, 3)).without(&Place::new(2, 1, 3, 2));
        let mut picture = Picture::new(6, 4).unwrap();
        let mut painter = Painter { on: &mut picture, clip: &clip, code: COPY_PATTERN };
        painter.fill(Place::ALL, &INK);
        painter.mask(-1, -1, 9, &[255; 81], 1);
        assert_eq!(seen(&picture), ["......", ".#.##.", ".####.", "......"]);
        // Twice the other way around is nothing.
        let mut painter = Painter { on: &mut picture, clip: &clip, code: mode(7) };
        painter.fill(Place::ALL, &INK);
        assert!(picture.pixels.iter().all(|&p| p == 0));
        assert_eq!(mixed(0xffffff, 0, 128), 0x808080);
    }

    #[test]
    fn pictures_are_stretched_and_turned() {
        let from = Picture { width: 2, height: 2, pixels: vec![1, 2, 3, 4] };
        let all = Region::of(Place::ALL);
        let draw = |to: Place, part: Place| {
            let mut picture = Picture::new(4, 4).unwrap();
            Painter { on: &mut picture, clip: &all, code: COPY_SOURCE }.picture(to, &from, part, &Brush::None, &|c, _| (c != 4).then_some(c));
            picture.pixels
        };
        let whole = Place::new(0, 0, 2, 2);
        assert_eq!(draw(Place::new(1, 1, 3, 3), whole), [0, 0, 0, 0, 0, 1, 2, 0, 0, 3, 0, 0, 0, 0, 0, 0]);
        assert_eq!(draw(Place::new(0, 0, 4, 4), whole), [1, 1, 2, 2, 1, 1, 2, 2, 3, 3, 0, 0, 3, 3, 0, 0]);
        // From right to left.
        assert_eq!(draw(Place::new(2, 0, 0, 2), whole)[..2], [2, 1]);
        assert_eq!(draw(Place::new(0, 0, 1, 1), whole)[0], 0, "the middle is the one left out");
        let tiles = Brush::Tiles { picture: from.clone(), x: 1, y: 0 };
        assert_eq!([tiles.at(1, 0), tiles.at(0, 0), tiles.at(-1, 3)], [1, 2, 3]);
    }
}
