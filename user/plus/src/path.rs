//! Paths as GDI+ has them: points and what each of them is.

use alloc::{vec, vec::Vec};
use core::f64::consts::PI;

use wolfos_cocoa::path::{Path, Step};
use wolfos_cocoa::shape::{Matrix, Point};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
}
pub const fn spot(x: f32, y: f32) -> Spot {
    Spot { x, y }
}
impl Spot {
    pub fn fine(self) -> Point {
        Point { x: self.x.into(), y: self.y.into() }
    }
    pub fn of(p: Point) -> Self {
        Self { x: p.x as f32, y: p.y as f32 }
    }
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Field {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
pub const fn field(x: f32, y: f32, width: f32, height: f32) -> Field {
    Field { x, y, width, height }
}

pub const START: u8 = 0;
pub const LINE: u8 = 1;
pub const CURVE: u8 = 3;
const KIND: u8 = 7;
pub const MARKER: u8 = 0x20;
pub const CLOSE: u8 = 0x80;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub points: Vec<Spot>,
    pub kinds: Vec<u8>,
    /// What it goes around twice is inside.
    pub winding: bool,
    /// The next piece is a figure of its own.
    pub fresh: bool,
}

impl Shape {
    fn open(&self) -> bool {
        !self.fresh && self.kinds.last().is_some_and(|k| k & CLOSE == 0)
    }
    fn push(&mut self, p: Spot, kind: u8) {
        self.points.push(p);
        self.kinds.push(kind);
    }
    /// Go to where a piece begins: with a line, if a figure is open.
    pub fn join(&mut self, p: Spot) {
        if !self.open() {
            self.push(p, START);
        } else if self.points.last() != Some(&p) {
            self.push(p, LINE);
        }
        self.fresh = false;
    }
    pub fn close(&mut self) {
        if let Some(kind) = self.kinds.last_mut() {
            *kind |= CLOSE;
        }
        self.fresh = true;
    }
    pub fn close_all(&mut self) {
        let count = self.kinds.len();
        for n in 0..count {
            if n + 1 == count || self.kinds[n + 1] & KIND == START {
                self.kinds[n] |= CLOSE;
            }
        }
        self.fresh = true;
    }
    pub fn lines(&mut self, points: &[Spot]) {
        let Some((&first, rest)) = points.split_first() else { return };
        self.join(first);
        rest.iter().for_each(|&p| self.push(p, LINE));
    }
    /// One point, and three for each curve; false if there are others.
    pub fn curves(&mut self, points: &[Spot]) -> bool {
        if points.len() < 4 || points.len() % 3 != 1 {
            return false;
        }
        self.join(points[0]);
        points[1..].iter().for_each(|&p| self.push(p, CURVE));
        true
    }
    pub fn polygon(&mut self, points: &[Spot]) {
        self.fresh = true;
        self.lines(points);
        self.close();
    }
    pub fn rect(&mut self, r: Field) {
        self.polygon(&[spot(r.x, r.y), spot(r.x + r.width, r.y), spot(r.x + r.width, r.y + r.height), spot(r.x, r.y + r.height)]);
    }
    pub fn oval(&mut self, r: Field) {
        self.fresh = true;
        self.curves(&arc(r, 0., 360.));
        self.close();
    }
    pub fn arc(&mut self, r: Field, start: f32, sweep: f32) {
        self.curves(&arc(r, start, sweep));
    }
    pub fn pie(&mut self, r: Field, start: f32, sweep: f32) {
        self.fresh = true;
        let edge = arc(r, start, sweep);
        if sweep.abs() < 360. {
            self.join(spot(r.x + r.width / 2., r.y + r.height / 2.));
        }
        self.curves(&edge);
        self.close();
    }
    /// Through these points; closed, or from piece `from` as many as `count`.
    pub fn through(&mut self, points: &[Spot], tension: f32, closed: bool, from: usize, count: usize) -> bool {
        let n = points.len();
        if n < 2 || (!closed && from.checked_add(count).is_none_or(|end| end >= n)) || count == 0 {
            return false;
        }
        let at = |i: isize| if closed { points[i.rem_euclid(n as isize) as usize] } else { points[i.clamp(0, n as isize - 1) as usize] };
        let by = tension / 3.;
        let mut all = vec![at(from as isize)];
        for i in from as isize..(from + count) as isize {
            let [a, b, c, d] = [at(i - 1), at(i), at(i + 1), at(i + 2)];
            all.extend([spot(b.x + (c.x - a.x) * by, b.y + (c.y - a.y) * by), spot(c.x - (d.x - b.x) * by, c.y - (d.y - b.y) * by), c]);
        }
        if closed {
            self.fresh = true;
        }
        self.curves(&all);
        if closed {
            self.close();
        }
        true
    }
    pub fn add(&mut self, other: &Self, connects: bool) {
        let Some(&first) = other.points.first() else { return };
        let from = if connects && self.open() {
            self.join(first);
            if let (Some(last), Some(kind)) = (self.kinds.last_mut(), other.kinds.first()) {
                *last |= kind & !KIND;
            }
            1
        } else {
            0
        };
        self.points.extend(&other.points[from..]);
        self.kinds.extend(&other.kinds[from..]);
        self.fresh = other.fresh;
    }
    pub fn turned(&mut self, by: &Matrix) {
        self.points.iter_mut().for_each(|p| *p = Spot::of(by.of(p.fine())));
    }
    /// Each figure the other way around, the last one first.
    pub fn reverse(&mut self) {
        let old = core::mem::take(&mut self.kinds);
        let count = old.len();
        self.points.reverse();
        let mut end = count;
        while end > 0 {
            let start = (0..end).rev().find(|&n| old[n] & KIND == START).unwrap_or(0);
            let closed = old[end - 1] & CLOSE;
            self.kinds.push(START);
            // What a point is says how one comes to it.
            self.kinds.extend((start + 1..end).rev().map(|n| old[n] & KIND));
            if let Some(last) = self.kinds.last_mut() {
                *last |= closed;
            }
            end = start;
        }
    }
    /// To draw it with, moved and turned.
    pub fn path(&self, by: &Matrix) -> Path {
        let mut path = Path::default();
        let mut n = 0;
        while n < self.points.len() {
            let at = |i: usize| by.of(self.points[i].fine());
            let kind = self.kinds[n] & KIND;
            let last = if kind == CURVE && n + 2 < self.points.len() {
                path.0.push(Step::Curve(at(n), at(n + 1), at(n + 2)));
                n + 2
            } else {
                path.0.push(if kind == START || n == 0 { Step::Move(at(n)) } else { Step::Line(at(n)) });
                n
            };
            if self.kinds[last] & CLOSE != 0 {
                path.close();
            }
            n = last + 1;
        }
        path
    }
    pub fn from_path(path: &Path, winding: bool) -> Self {
        let mut all = Self { winding, ..Self::default() };
        for step in &path.0 {
            match *step {
                Step::Move(p) => all.push(Spot::of(p), START),
                Step::Line(p) => all.push(Spot::of(p), LINE),
                Step::Curve(a, b, p) => [a, b, p].into_iter().for_each(|p| all.push(Spot::of(p), CURVE)),
                Step::Close => all.close(),
            }
        }
        all
    }
    /// Straight lines only, nowhere farther off than `fine`.
    pub fn flat(&self, by: &Matrix, fine: f64) -> Self {
        let mut all = Self { winding: self.winding, ..Self::default() };
        for run in self.path(by).runs(fine) {
            for (n, p) in run.points.iter().enumerate() {
                all.push(Spot::of(*p), if n == 0 { START } else { LINE });
            }
            if run.closed {
                all.close();
            }
        }
        all
    }
    /// The least that has all of it; nothing has none.
    pub fn bounds(&self, by: &Matrix) -> Field {
        around(&self.flat(by, 0.05).points)
    }
}
pub fn around(points: &[Spot]) -> Field {
    let Some(&first) = points.first() else { return Field::default() };
    let (low, high) = points.iter().fold((first, first), |(l, h), p| (spot(l.x.min(p.x), l.y.min(p.y)), spot(h.x.max(p.x), h.y.max(p.y))));
    field(low.x, low.y, high.x - low.x, high.y - low.y)
}

/// A part of an ellipse, in degrees and with the clock, as curves.
fn arc(r: Field, start: f32, sweep: f32) -> Vec<Spot> {
    let (w, h) = (f64::from(r.width) / 2., f64::from(r.height) / 2.);
    let (cx, cy) = (f64::from(r.x) + w, f64::from(r.y) + h);
    // An angle is where one looks, not how far along the ellipse one went.
    let place = |degrees: f64| {
        let angle = degrees * PI / 180.;
        let (sin, cos) = libm::sincos(angle);
        // Both lie in the same quarter.
        angle + if w == 0. || h == 0. { 0. } else { libm::atan2(sin * w.abs(), cos * h.abs()) - libm::atan2(sin, cos) }
    };
    let (start, sweep) = (f64::from(start), f64::from(sweep).clamp(-360., 360.));
    let (from, to) = (place(start), if sweep.abs() == 360. { place(start) + sweep.signum() * 2. * PI } else { place(start + sweep) });
    let count = libm::ceil((to - from).abs() / (PI / 2.) - 1e-6).max(1.) as usize;
    let by = (to - from) / count as f64;
    let arm = 4. / 3. * libm::tan(by / 4.);
    let mut all = vec![];
    for n in 0..count {
        let ((s, c), (t, d)) = (libm::sincos(from + by * n as f64), libm::sincos(from + by * (n + 1) as f64));
        let at = |x: f64, y: f64| spot((cx + w * x) as f32, (cy + h * y) as f32);
        if n == 0 {
            all.push(at(c, s));
        }
        all.extend([at(c - arm * s, s + arm * c), at(d + arm * t, t - arm * d), at(d, t)]);
    }
    all
}

/// Only the outer edge of straight figures, with nothing inside that is
/// crossed: every line is cut where another meets it, and of its pieces those
/// stay that have an inside on one side only.
pub fn outline(shape: &Shape) -> Shape {
    let flat = shape.flat(&Matrix::SAME, 0.25);
    let mut edges: Vec<(Point, Point)> = Vec::new();
    let mut from = 0;
    for n in 0..flat.points.len() {
        if n + 1 == flat.points.len() || flat.kinds[n + 1] & KIND == START {
            for i in from..=n {
                let (a, b) = (flat.points[i], flat.points[if i == n { from } else { i + 1 }]);
                if a != b {
                    edges.push((a.fine(), b.fine()));
                }
            }
            from = n + 1;
        }
    }
    if edges.len() > 4096 {
        return flat;
    }
    let mut pieces: Vec<(Point, Point)> = Vec::new();
    for &(a, b) in &edges {
        let mut cuts = vec![0., 1.];
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let long = dx * dx + dy * dy;
        for &(c, d) in &edges {
            let (ex, ey) = (d.x - c.x, d.y - c.y);
            let cross = dx * ey - dy * ex;
            if cross.abs() > 1e-9 {
                let (t, u) = (((c.x - a.x) * ey - (c.y - a.y) * ex) / cross, ((c.x - a.x) * dy - (c.y - a.y) * dx) / cross);
                if t > 0. && t < 1. && (-1e-9..=1. + 1e-9).contains(&u) {
                    cuts.push(t);
                }
            } else {
                // Beside each other: where the other one ends.
                cuts.extend([c, d].iter().filter(|p| (dx * (p.y - a.y) - dy * (p.x - a.x)).abs() < 1e-6 * long).map(|p| ((p.x - a.x) * dx + (p.y - a.y) * dy) / long).filter(|t| *t > 0. && *t < 1.));
            }
        }
        cuts.sort_by(f64::total_cmp);
        // The same place is written the same way, whoever found it.
        let at = |t: f64| Point { x: libm::round((a.x + dx * t) * 4096.) / 4096., y: libm::round((a.y + dy * t) * 4096.) / 4096. };
        pieces.extend(cuts.windows(2).map(|w| (at(w[0]), at(w[1]))).filter(|(a, b)| a != b));
    }
    let inside = |x: f64, y: f64| {
        let mut around = 0;
        for &(a, b) in &edges {
            if (a.y <= y) != (b.y <= y) && a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x) > x {
                around += if a.y <= y { 1 } else { -1 };
            }
        }
        if shape.winding { around != 0 } else { around % 2 != 0 }
    };
    let mut kept: Vec<(Point, Point)> = Vec::new();
    for (a, b) in pieces {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let by = 1e-3 / libm::sqrt(dx * dx + dy * dy);
        let (mx, my) = ((a.x + b.x) / 2., (a.y + b.y) / 2.);
        let (left, right) = (inside(mx + dy * by, my - dx * by), inside(mx - dy * by, my + dx * by));
        // The inside is always on the same side of it.
        let piece = if right { (a, b) } else { (b, a) };
        if left != right && !kept.contains(&piece) {
            kept.push(piece);
        }
    }
    let mut out = Shape { winding: true, ..Shape::default() };
    while let Some((first, mut at)) = kept.pop() {
        let mut points = vec![first];
        while at != first {
            points.push(at);
            let Some(n) = kept.iter().position(|(a, _)| *a == at) else { break };
            at = kept.swap_remove(n).1;
        }
        // Points on the way of a straight line are none.
        let count = points.len();
        let corner = |n: usize| {
            let [a, b, c] = [points[(n + count - 1) % count], points[n], points[(n + 1) % count]];
            ((b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x)).abs() > 1e-6
        };
        let points: Vec<Spot> = (0..count).filter(|&n| corner(n)).map(|n| Spot::of(points[n])).collect();
        if points.len() > 2 {
            out.polygon(&points);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_are_joined_with_lines() {
        let mut p = Shape::default();
        p.lines(&[spot(0., 0.), spot(10., 0.)]);
        p.lines(&[spot(10., 0.), spot(10., 5.)]);
        p.lines(&[spot(0., 5.), spot(0., 1.)]);
        p.close();
        p.rect(field(1., 1., 2., 2.));
        p.lines(&[spot(7., 7.), spot(8., 8.)]);
        assert_eq!(p.kinds, [0, 1, 1, 1, 0x81, 0, 1, 1, 0x81, 0, 1]);
        p.close_all();
        assert_eq!(p.kinds[10], 0x81);
        assert_eq!(p.bounds(&Matrix::SAME), field(0., 0., 10., 8.));
        assert!(!p.curves(&[Spot::default(); 5]) && p.curves(&[Spot::default(); 7]));
    }

    #[test]
    fn arcs_are_where_one_looks() {
        let mut p = Shape::default();
        p.arc(field(0., 0., 20., 10.), 0., 90.);
        assert_eq!((p.points[0], p.points[3]), (spot(20., 5.), spot(10., 10.)));
        // 45 degrees of a flat ellipse: there x and y are as far from the middle.
        let one = arc(field(-20., -10., 40., 20.), 45., 90.);
        assert!((one[0].x - one[0].y).abs() < 1e-4 && one[0].x > 8.9 && one[0].x < 9.);
        for (start, sweep) in [(170., 30.), (-190., 20.), (350., 40.), (180., 180.), (90., -270.), (-180., 90.), (540., 10.)] {
            let all = arc(field(-10., -10., 20., 20.), start, sweep);
            let end = all[all.len() - 1];
            let (s, c) = libm::sincosf((start + sweep) * core::f32::consts::PI / 180.);
            assert!((end.x - 10. * c).abs() < 1e-3 && (end.y - 10. * s).abs() < 1e-3, "{start} {sweep}: {end:?}");
            assert_eq!(all.len(), 1 + 3 * (sweep.abs() / 90.).ceil() as usize, "{start} {sweep}");
        }
        assert_eq!(arc(field(0., 0., 2., 2.), 30., 720.).len(), 13);
        let mut p = Shape::default();
        p.pie(field(0., 0., 20., 20.), 0., 90.);
        assert_eq!((p.points[0], p.points[1], p.kinds.as_slice()), (spot(10., 10.), spot(20., 10.), &[0, 1, 3, 3, 0x83][..]));
    }

    #[test]
    fn a_curve_goes_through_its_points() {
        let points = [spot(0., 0.), spot(3., 3.), spot(6., 0.), spot(9., 3.)];
        let mut p = Shape::default();
        assert!(p.through(&points, 0.5, false, 0, 3));
        assert_eq!((p.points.len(), p.points[3], p.points[1]), (10, points[1], spot(0.5, 0.5)));
        assert_eq!((p.points[2], p.points[4]), (spot(2., 3.), spot(4., 3.)));
        assert!(!p.through(&points, 0.5, false, 1, 3));
        let mut p = Shape::default();
        assert!(p.through(&points, 0.5, true, 0, 4));
        assert_eq!((p.points.len(), p.points[12], p.kinds[12]), (13, points[0], 0x83));
    }

    #[test]
    fn backwards_and_together() {
        let mut p = Shape::default();
        p.curves(&[spot(0., 0.), spot(1., 0.), spot(2., 0.), spot(3., 0.)]);
        p.lines(&[spot(3., 0.), spot(4., 0.)]);
        p.close();
        p.lines(&[spot(9., 9.), spot(8., 8.)]);
        let old = p.clone();
        p.reverse();
        assert_eq!(p.kinds, [0, 1, 0, 1, 3, 3, 0x83]);
        assert_eq!((p.points[0], p.points[2], p.points[6]), (spot(8., 8.), spot(4., 0.), spot(0., 0.)));
        p.reverse();
        assert_eq!((p.points, p.kinds), (old.points.clone(), old.kinds.clone()));
        let mut q = Shape::default();
        q.lines(&[spot(1., 1.), spot(2., 2.)]);
        let mut r = q.clone();
        q.add(&old, true);
        r.add(&old, false);
        assert_eq!((q.kinds.as_slice(), r.kinds[2]), (&[0, 1, 1, 3, 3, 3, 0x81, 0, 1][..], 0));
    }

    #[test]
    fn an_outline_has_nothing_inside() {
        let mut p = Shape { winding: true, ..Shape::default() };
        p.rect(field(0., 0., 10., 10.));
        p.rect(field(5., 5., 10., 10.));
        let out = outline(&p);
        assert_eq!(out.points.len(), 8);
        assert_eq!(out.kinds.iter().filter(|k| **k & 0x80 != 0).count(), 1);
        assert!(!out.points.contains(&spot(5., 5.)) && out.points.contains(&spot(10., 5.)));
        // Beside each other they are one; one in the other is a hole or is not.
        let mut p = Shape { winding: true, ..Shape::default() };
        p.rect(field(0., 0., 10., 10.));
        p.rect(field(10., 0., 10., 10.));
        assert_eq!(outline(&p).bounds(&Matrix::SAME), field(0., 0., 20., 10.));
        assert_eq!(outline(&p).points.len(), 4);
        let mut p = Shape::default();
        p.rect(field(0., 0., 10., 10.));
        p.rect(field(2., 2., 4., 4.));
        assert_eq!(outline(&p).points.len(), 8);
        p.winding = true;
        assert_eq!(outline(&p).points.len(), 4);
    }
}
