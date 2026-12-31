//! Paths: lines and curves, their dashes, and the outline of a stroke.

use alloc::{vec, vec::Vec};
use core::f64::consts::{PI, TAU};

use crate::shape::{Matrix, Point, Rect, around};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

/// A line of points, and whether its end is its begin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub points: Vec<Point>,
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}
/// How a stroke looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter: f64,
}
impl Default for Stroke {
    fn default() -> Self {
        Self { width: 1., cap: Cap::Butt, join: Join::Miter, miter: 10. }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path(pub Vec<Step>);

const fn at(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn between(a: Point, b: Point, t: f64) -> Point {
    at(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}
/// How far on the way of a curve that turns by a part of a circle its two
/// other points are.
fn arm(turn: f64) -> f64 {
    4. / 3. * libm::tan(turn / 4.)
}
/// More than this no path has: a dash can be very short.
const MOST: usize = 200_000;

impl Path {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Where the next line starts.
    pub fn here(&self) -> Option<Point> {
        match self.0.last()? {
            Step::Move(p) | Step::Line(p) | Step::Curve(_, _, p) => Some(*p),
            Step::Close => self.0.iter().rev().find_map(|step| if let Step::Move(p) = step { Some(*p) } else { None }),
        }
    }
    pub fn go(&mut self, x: f64, y: f64) {
        self.0.push(Step::Move(at(x, y)));
    }
    pub fn line(&mut self, x: f64, y: f64) {
        self.0.push(if self.0.is_empty() { Step::Move(at(x, y)) } else { Step::Line(at(x, y)) });
    }
    pub fn curve(&mut self, a: Point, b: Point, to: Point) {
        if self.0.is_empty() {
            self.0.push(Step::Move(a));
        }
        self.0.push(Step::Curve(a, b, to));
    }
    /// With one point in between.
    pub fn bow(&mut self, by: Point, to: Point) {
        let from = self.here().unwrap_or(by);
        self.curve(between(from, by, 2. / 3.), between(to, by, 2. / 3.), to);
    }
    pub fn close(&mut self) {
        if !matches!(self.0.last(), None | Some(Step::Close)) {
            self.0.push(Step::Close);
        }
    }
    pub fn rect(&mut self, r: Rect) {
        self.go(r.at.x, r.at.y);
        self.line(r.right(), r.at.y);
        self.line(r.right(), r.top());
        self.line(r.at.x, r.top());
        self.close();
    }
    /// A rectangle with round corners.
    pub fn round(&mut self, r: Rect, by: f64) {
        self.oval_corners(r, by.min(r.size.width / 2.).max(0.), by.min(r.size.height / 2.).max(0.));
    }
    pub fn oval(&mut self, r: Rect) {
        self.oval_corners(r, r.size.width / 2., r.size.height / 2.);
    }
    fn oval_corners(&mut self, r: Rect, w: f64, h: f64) {
        let k = 1. - arm(PI / 2.);
        let (left, low, right, top) = (r.at.x, r.at.y, r.right(), r.top());
        self.go(right, low + h);
        self.line(right, top - h);
        self.curve(at(right, top - h * k), at(right - w * k, top), at(right - w, top));
        self.line(left + w, top);
        self.curve(at(left + w * k, top), at(left, top - h * k), at(left, top - h));
        self.line(left, low + h);
        self.curve(at(left, low + h * k), at(left + w * k, low), at(left + w, low));
        self.line(right - w, low);
        self.curve(at(right - w * k, low), at(right, low + h * k), at(right, low + h));
        self.close();
    }
    /// A part of a circle, from one angle to another, the short way of its
    /// direction, with a line to where it starts. As Core Graphics has it: a
    /// circle and more is a whole one if it goes on in its direction.
    pub fn arc(&mut self, center: Point, radius: f64, from: f64, to: f64, clockwise: bool) {
        if ![center.x, center.y, radius, from, to].iter().all(|n| n.is_finite()) {
            return;
        }
        let mut turn = to - from;
        if clockwise {
            turn = -turn;
        }
        turn = if turn >= TAU { TAU } else if turn < 0. { turn - TAU * libm::floor(turn / TAU) } else { turn };
        if clockwise {
            turn = -turn;
        }
        let on = |angle: f64| at(center.x + radius * libm::cos(angle), center.y + radius * libm::sin(angle));
        let start = on(from);
        self.line(start.x, start.y);
        let count = libm::ceil(turn.abs() / (PI / 2.) - 1e-9).max(0.);
        let by = turn / count.max(1.);
        let k = radius * arm(by);
        for n in 0..count as usize {
            let (a, b) = (from + by * n as f64, from + by * (n + 1) as f64);
            let (p, q) = (on(a), on(b));
            self.curve(at(p.x - k * libm::sin(a), p.y + k * libm::cos(a)), at(q.x + k * libm::sin(b), q.y - k * libm::cos(b)), q);
        }
    }
    /// A round corner: towards `a` and from there towards `b`, by a circle that touches
    /// both ways. It goes on from where the circle ends.
    pub fn arc_to(&mut self, a: Point, b: Point, radius: f64) {
        let from = self.here().unwrap_or(a);
        let (u, v) = ((from.x - a.x, from.y - a.y), (b.x - a.x, b.y - a.y));
        let (long, wide) = (libm::hypot(u.0, u.1), libm::hypot(v.0, v.1));
        let cross = u.0 * v.1 - u.1 * v.0;
        // There is no corner where both ways are one, or nowhere to go.
        if ![long, wide, cross, radius].iter().all(|n| n.is_finite()) || cross.abs() < 1e-12 * long * wide || long * wide == 0. || radius <= 0. {
            self.line(a.x, a.y);
            return;
        }
        let half = libm::atan2(cross.abs(), u.0 * v.0 + u.1 * v.1) / 2.;
        let (near, far) = (radius / libm::tan(half), radius / libm::sin(half));
        let (p, q) = ((u.0 / long, u.1 / long), (v.0 / wide, v.1 / wide));
        let middle = libm::hypot(p.0 + q.0, p.1 + q.1);
        let center = at(a.x + (p.0 + q.0) / middle * far, a.y + (p.1 + q.1) / middle * far);
        let angle = |way: (f64, f64)| libm::atan2(a.y + way.1 * near - center.y, a.x + way.0 * near - center.x);
        self.arc(center, radius, angle(p), angle(q), cross > 0.);
    }
    pub fn add(&mut self, other: &Self, by: &Matrix) {
        self.0.extend(other.moved(by).0);
    }
    pub fn moved(&self, by: &Matrix) -> Self {
        Self(self.0.iter().map(|step| match *step {
            Step::Move(p) => Step::Move(by.of(p)),
            Step::Line(p) => Step::Line(by.of(p)),
            Step::Curve(a, b, p) => Step::Curve(by.of(a), by.of(b), by.of(p)),
            Step::Close => Step::Close,
        }).collect())
    }
    /// What all its points lie in, those beside curves too.
    pub fn bounds(&self) -> Option<Rect> {
        around(self.0.iter().flat_map(|step| match *step {
            Step::Move(p) | Step::Line(p) => vec![p],
            Step::Curve(a, b, p) => vec![a, b, p],
            Step::Close => Vec::new(),
        }))
    }
    /// Only straight lines, nowhere farther from the curves than `fine`.
    pub fn runs(&self, fine: f64) -> Vec<Run> {
        let mut out: Vec<Run> = Vec::new();
        let mut now = Run::default();
        let good = |p: Point| p.x.is_finite() && p.y.is_finite();
        for step in &self.0 {
            match *step {
                Step::Move(p) => {
                    out.push(core::mem::take(&mut now));
                    now.points.extend(good(p).then_some(p));
                }
                Step::Line(p) => now.points.extend(good(p).then_some(p)),
                Step::Curve(a, b, to) => {
                    let Some(&from) = now.points.last().filter(|_| good(a) && good(b) && good(to)) else { continue };
                    // How far it is from its straight line, at the most.
                    let off = |p: Point, q: Point, r: Point| libm::hypot(p.x - 2. * q.x + r.x, p.y - 2. * q.y + r.y);
                    let bend = off(from, a, b).max(off(a, b, to));
                    let count = libm::ceil(libm::sqrt(0.75 * bend / fine.max(1e-6))).clamp(1., 256.);
                    for n in 1..=count as usize {
                        let t = n as f64 / count;
                        let (p, q, r) = (between(from, a, t), between(a, b, t), between(b, to, t));
                        now.points.push(between(between(p, q, t), between(q, r, t), t));
                    }
                }
                Step::Close => {
                    let first = now.points.first().copied();
                    now.closed = true;
                    out.push(core::mem::take(&mut now));
                    now.points.extend(first);
                }
            }
        }
        out.push(now);
        out.retain(|run| run.points.len() > 1 || run.closed && !run.points.is_empty());
        out
    }
    fn of_runs(runs: Vec<Run>) -> Self {
        let mut out = Self::default();
        for run in runs {
            let mut points = run.points.into_iter();
            out.0.extend(points.next().map(Step::Move));
            out.0.extend(points.map(Step::Line));
            if run.closed {
                out.0.push(Step::Close);
            }
        }
        out
    }

    /// Only parts of it: `lengths` say how long there is a line, how long there
    /// is none, and so on, `phase` how far in that it begins.
    pub fn dashed(&self, phase: f64, lengths: &[f64], fine: f64) -> Self {
        let whole: f64 = lengths.iter().sum();
        if !(whole > 0.) || !phase.is_finite() || !whole.is_finite() || lengths.iter().any(|&n| n < 0.) {
            return self.clone();
        }
        // An odd number of them is gone through twice.
        let around = whole * if lengths.len().is_multiple_of(2) { 1. } else { 2. };
        let mut start = phase - around * libm::floor(phase / around);
        let mut first = 0;
        while start >= lengths[first % lengths.len()] && first < 2 * lengths.len() {
            start -= lengths[first % lengths.len()];
            first += 1;
        }
        let (mut out, mut count) = (Vec::new(), 0);
        for run in self.runs(fine) {
            let mut points = run.points;
            if run.closed {
                points.extend(points.first().copied());
            }
            let (mut part, mut left) = (first, lengths[first % lengths.len()] - start);
            let mut now: Vec<Point> = if part % 2 == 0 { vec![points[0]] } else { Vec::new() };
            for pair in points.windows(2) {
                let long = libm::hypot(pair[1].x - pair[0].x, pair[1].y - pair[0].y);
                let mut done = 0.;
                while long - done > left && count < MOST {
                    done += left;
                    count += 1;
                    let p = between(pair[0], pair[1], done / long);
                    if part % 2 == 0 {
                        now.push(p);
                        out.push(Run { points: core::mem::take(&mut now), closed: false });
                    } else {
                        now = vec![p];
                    }
                    part += 1;
                    left = lengths[part % lengths.len()];
                }
                left -= long - done;
                if part % 2 == 0 {
                    now.push(pair[1]);
                }
            }
            if now.len() > 1 {
                out.push(Run { points: now, closed: false });
            }
        }
        Self::of_runs(out)
    }

    /// The outline of a stroke along it, to be filled by how often it goes around.
    pub fn stroked(&self, how: &Stroke, fine: f64) -> Self {
        let by = how.width / 2.;
        let mut out = Self::default();
        if !(by > 0.) || !by.is_finite() {
            return out;
        }
        for mut run in self.runs(fine) {
            run.points.dedup();
            if run.closed && run.points.len() > 1 && run.points.first() == run.points.last() {
                run.points.pop();
            }
            let points = &run.points;
            if points.len() == 1 {
                // Nothing but its ends, if they reach out.
                let p = points[0];
                let around = Rect::new(p.x - by, p.y - by, how.width, how.width);
                match how.cap {
                    Cap::Butt => {}
                    Cap::Round => out.oval(around),
                    Cap::Square => out.rect(around),
                }
                continue;
            }
            if run.closed && points.len() > 2 {
                // Once along each side.
                for back in [false, true] {
                    let mut ring: Vec<Point> = points.clone();
                    if back {
                        ring.reverse();
                    }
                    let count = ring.len();
                    let mut side = Vec::new();
                    for n in 0..count {
                        corner(&mut side, ring[(n + count - 1) % count], ring[n], ring[(n + 1) % count], by, how, fine);
                    }
                    out.0.extend(Self::of_runs(vec![Run { points: side, closed: true }]).0);
                }
                continue;
            }
            let mut side = Vec::new();
            for back in [false, true] {
                let mut line = points.clone();
                if back {
                    line.reverse();
                }
                side.push(aside(line[0], line[1], line[0], by));
                for three in line.windows(3) {
                    corner(&mut side, three[0], three[1], three[2], by, how, fine);
                }
                let [.., from, end] = line[..] else { continue };
                end_of(&mut side, from, end, by, how.cap, fine);
            }
            out.0.extend(Self::of_runs(vec![Run { points: side, closed: true }]).0);
        }
        out
    }
}

/// `at`, moved to the side of the way from `a` to `b`.
fn aside(a: Point, b: Point, place: Point, by: f64) -> Point {
    let (x, y) = (b.x - a.x, b.y - a.y);
    let long = libm::hypot(x, y).max(1e-12);
    at(place.x + y / long * by, place.y - x / long * by)
}
/// Points on a circle from one to another of its points, `turn` around.
fn bend(out: &mut Vec<Point>, center: Point, from: Point, turn: f64, by: f64, fine: f64) {
    let step = 2. * libm::acos((1. - fine / by).clamp(0., 0.999));
    let count = libm::ceil(turn.abs() / step).clamp(1., 128.);
    let start = libm::atan2(from.y - center.y, from.x - center.x);
    for n in 0..=count as usize {
        let angle = start + turn * n as f64 / count;
        out.push(at(center.x + by * libm::cos(angle), center.y + by * libm::sin(angle)));
    }
}
fn corner(out: &mut Vec<Point>, before: Point, here: Point, after: Point, by: f64, how: &Stroke, fine: f64) {
    let (a, b) = (aside(before, here, here, by), aside(here, after, here, by));
    let (one, two) = ((here.x - before.x, here.y - before.y), (after.x - here.x, after.y - here.y));
    let turn = libm::atan2(one.0 * two.1 - one.1 * two.0, one.0 * two.0 + one.1 * two.1);
    if turn <= 0. {
        // On its inner side both lines simply go through the corner.
        out.extend([a, here, b]);
        return;
    }
    match how.join {
        Join::Round => bend(out, here, a, turn, by, fine),
        Join::Miter if 1. <= how.miter * libm::cos(turn / 2.) => {
            // The corner lies where both sides meet.
            let long = by / libm::cos(turn / 2.);
            let angle = libm::atan2(a.y - here.y, a.x - here.x) + turn / 2.;
            out.extend([a, at(here.x + long * libm::cos(angle), here.y + long * libm::sin(angle)), b]);
        }
        _ => out.extend([a, b]),
    }
}
fn end_of(out: &mut Vec<Point>, from: Point, end: Point, by: f64, cap: Cap, fine: f64) {
    let a = aside(from, end, end, by);
    match cap {
        Cap::Butt => out.push(a),
        Cap::Round => bend(out, end, a, PI, by, fine),
        Cap::Square => {
            let long = libm::hypot(end.x - from.x, end.y - from.y).max(1e-12);
            let far = at(end.x + (end.x - from.x) / long * by, end.y + (end.y - from.y) / long * by);
            out.extend([aside(from, end, far, by), aside(from, end, far, -by)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much is inside, by how often it goes around: twice the area each run
    /// has with its sign.
    fn area(path: &Path) -> f64 {
        path.runs(0.001).iter().map(|run| {
            let p = &run.points;
            (0..p.len()).map(|n| (p[n], p[(n + 1) % p.len()])).map(|(a, b)| a.x * b.y - a.y * b.x).sum::<f64>() / 2.
        }).sum()
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 0.02 * b.abs().max(0.01), "{a} is not {b}");
    }

    #[test]
    fn circles_are_round() {
        let mut path = Path::default();
        path.oval(Rect::new(-5., -5., 10., 10.));
        near(area(&path), PI * 25.);
        let mut path = Path::default();
        path.arc(at(3., 4.), 5., 0., TAU, false);
        near(area(&path), PI * 25.);
        // A quarter either way, and what is left of it.
        for (from, to, clockwise, part) in [(0., PI / 2., false, 0.25), (PI / 2., 0., true, -0.25), (0., PI / 2., true, -0.75), (PI / 2., 0., false, 0.75)] {
            let mut path = Path::default();
            path.go(0., 0.);
            path.arc(at(0., 0.), 2., from, to, clockwise);
            near(area(&path), PI * 4. * part);
        }
        let mut path = Path::default();
        path.round(Rect::new(0., 0., 10., 6.), 2.);
        near(area(&path), 60. - (4. - PI) * 4.);
        assert_eq!(path.bounds(), Some(Rect::new(0., 0., 10., 6.)));
    }

    #[test]
    fn strokes_have_their_width() {
        let how = |cap, join| Stroke { width: 2., cap, join, miter: 10. };
        let mut line = Path::default();
        line.go(0., 0.);
        line.line(10., 0.);
        near(area(&line.stroked(&how(Cap::Butt, Join::Miter), 0.001)), 20.);
        near(area(&line.stroked(&how(Cap::Square, Join::Miter), 0.001)), 24.);
        near(area(&line.stroked(&how(Cap::Round, Join::Miter), 0.001)), 20. + PI);
        // Around a square: a ring, with its corners or without.
        let mut ring = Path::default();
        ring.rect(Rect::new(0., 0., 10., 10.));
        let bounds = |join| ring.stroked(&how(Cap::Butt, join), 0.001);
        let square = bounds(Join::Miter).bounds().unwrap();
        near(square.at.x, -1.);
        near(square.size.width, 12.);
        // The inner loops at each corner are counted once more: two runs, and
        // the outer one says how the corners look.
        let outer = |join| area(&Path::of_runs(vec![bounds(join).runs(0.001)[0].clone()]));
        near(outer(Join::Miter), 144.);
        near(outer(Join::Round), 140. + PI);
        near(outer(Join::Bevel), 142.);
        // A sharp corner is cut off.
        let mut sharp = Path::default();
        sharp.go(0., 0.);
        sharp.line(10., 0.);
        sharp.line(0., 0.5);
        assert!(sharp.stroked(&how(Cap::Butt, Join::Miter), 0.001).bounds().unwrap().right() < 11.1);
        assert!(line.stroked(&Stroke { width: 0., ..Stroke::default() }, 0.1).is_empty());
        // Only a point.
        let mut point = Path::default();
        point.go(1., 1.);
        point.close();
        near(area(&point.stroked(&how(Cap::Round, Join::Miter), 0.001)), PI);
        assert!(point.stroked(&how(Cap::Butt, Join::Miter), 0.001).is_empty());
    }

    #[test]
    fn dashes() {
        let mut line = Path::default();
        line.go(0., 0.);
        line.line(10., 0.);
        let parts = |phase, lengths: &[f64]| line.dashed(phase, lengths, 0.1).runs(0.1).iter().map(|run| (run.points[0].x, run.points[1].x)).collect::<Vec<_>>();
        assert_eq!(parts(0., &[3., 1.]), [(0., 3.), (4., 7.), (8., 10.)]);
        assert_eq!(parts(2., &[3., 1.]), [(0., 1.), (2., 5.), (6., 9.)]);
        assert_eq!(parts(-1., &[3., 1.]), [(1., 4.), (5., 8.), (9., 10.)]);
        assert_eq!(parts(0., &[4.]), [(0., 4.), (8., 10.)]);
        assert_eq!(parts(0., &[]), [(0., 10.)]);
        assert_eq!(parts(0., &[0., 0.]), [(0., 10.)]);
        // Around a corner, and never without an end.
        let mut ring = Path::default();
        ring.rect(Rect::new(0., 0., 2., 2.));
        assert_eq!(ring.dashed(0., &[3., 1.], 0.1).runs(0.1), [Run { points: vec![at(0., 0.), at(2., 0.), at(2., 1.)], closed: false }, Run { points: vec![at(2., 2.), at(0., 2.), at(0., 1.)], closed: false }]);
        assert!(line.dashed(0., &[1e-9, 1e-9], 0.1).0.len() < 2 * MOST);
    }

    #[test]
    fn corners_are_round() {
        for (a, b, end) in [(at(10., 0.), at(10., 10.), at(10., 2.)), (at(10., 0.), at(10., -10.), at(10., -2.)), (at(10., 0.), at(0., 0.), at(10., 0.)), (at(10., 0.), at(20., 0.), at(10., 0.))] {
            let mut path = Path::default();
            path.go(0., 0.);
            path.arc_to(a, b, 2.);
            let here = path.here().unwrap();
            assert!((here.x - end.x).abs() < 1e-9 && (here.y - end.y).abs() < 1e-9, "{b:?} {here:?}");
            // It leaves the first way where the circle touches it, and stays inside of the corner.
            let bounds = path.bounds().unwrap();
            assert!(bounds.at.x >= -1e-9 && bounds.right() <= 10. + 1e-9 && bounds.size.height <= 2. + 1e-9);
        }
    }
    #[test]
    fn strange_numbers() {
        let mut path = Path::default();
        path.arc_to(at(f64::NAN, 1.), at(1e300, -1e300), 1e300);
        path.arc_to(at(0., 0.), at(0., 0.), 0.);
        path.close();
        path.curve(at(f64::NAN, 0.), at(1., 1.), at(2., f64::INFINITY));
        path.line(1., 2.);
        path.arc(at(0., 0.), f64::INFINITY, 0., 1., false);
        path.bow(at(1e300, 1e300), at(-1e300, 0.));
        path.close();
        path.close();
        let _ = path.stroked(&Stroke::default(), 0.1);
        let _ = path.dashed(1e300, &[1., 2.], 0.1);
        assert_eq!(Path::default().runs(0.1), []);
        assert_eq!(Path::default().bounds(), None);
    }
}
