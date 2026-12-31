//! What a pen leaves along a path, as a figure to be filled by how often it
//! goes around: the line, its dashes, and what stands at its ends.

use alloc::{rc::Rc, vec, vec::Vec};

use wolfos_cocoa::path::{Cap, Join, Path, Run, Step, Stroke};
use wolfos_cocoa::shape::{Matrix, Point, Rect};

/// An end a program made: figures in widths of the line, which goes along y and
/// ends at 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    pub fill: Option<Path>,
    pub line: Option<Path>,
    pub joins: u32,
    /// How the line itself ends, and how much earlier.
    pub base: u32,
    pub inset: f32,
    pub scale: f32,
    /// Those of an arrow: width, height, how far its middle is moved, filled.
    pub arrow: Option<(f32, f32, f32, bool)>,
}
impl Own {
    pub fn arrow(width: f32, height: f32, middle: f32, filled: bool) -> Self {
        let (w, h, m) = (f64::from(width) / 2., f64::from(height), f64::from(middle));
        let mut path = Path::default();
        path.go(-w, -h);
        path.line(0., 0.);
        path.line(w, -h);
        if filled {
            path.line(0., m - h);
            path.close();
        }
        let (fill, line) = if filled { (Some(path), None) } else { (None, Some(path)) };
        // The line ends where the arrow is as wide as it.
        let inset = if filled && width > 0. { (height / width).min(height - middle).max(0.) } else { 0. };
        Self { fill, line, joins: 0, base: 0, inset, scale: 1., arrow: Some((width, height, middle, filled)) }
    }
}
/// How a line ends: a number of `LineCap`, or one a program made.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Known(u32),
    Own(Rc<Own>),
}
impl End {
    pub const FLAT: Self = Self::Known(0);
    pub fn known(cap: u32) -> bool {
        matches!(cap, 0..=3 | 0x10..=0x14)
    }
    fn inset(&self) -> f64 {
        match self {
            Self::Own(own) => f64::from(own.inset * own.scale),
            // Up to where the arrow is as wide as the line.
            Self::Known(0x14) => 0.9,
            Self::Known(_) => 0.,
        }
    }
    /// The figure, in widths, outwards along y.
    fn figure(&self) -> Path {
        let mut path = Path::default();
        let mut corners = |all: &[(f64, f64)]| {
            path.go(all[0].0, all[0].1);
            all[1..].iter().for_each(|p| path.line(p.0, p.1));
            path.close();
        };
        match self {
            Self::Known(1) => corners(&[(-0.5, -0.01), (0.5, -0.01), (0.5, 0.5), (-0.5, 0.5)]),
            Self::Known(3) => corners(&[(-0.5, -0.01), (0.5, -0.01), (0.5, 0.), (0., 0.5), (-0.5, 0.)]),
            Self::Known(0x11) => corners(&[(-0.75, -0.75), (0.75, -0.75), (0.75, 0.75), (-0.75, 0.75)]),
            Self::Known(0x13) => corners(&[(0., -1.), (1., 0.), (0., 1.), (-1., 0.)]),
            Self::Known(0x14) => corners(&[(-1., -1.73), (1., -1.73), (0., 0.)]),
            Self::Known(2) => path.oval(Rect::new(-0.5, -0.5, 1., 1.)),
            Self::Known(0x12) => path.oval(Rect::new(-1., -1., 2., 2.)),
            Self::Known(_) => {}
            Self::Own(own) => {
                let by = f64::from(own.scale);
                if let Some(fill) = &own.fill {
                    path.add(&whole(fill), &Matrix::scale(by, by));
                }
                if let Some(line) = &own.line {
                    let stroke = Stroke { width: 1., join: join(own.joins), ..Stroke::default() };
                    path.add(&line.moved(&Matrix::scale(by, by)).stroked(&stroke, 0.02), &Matrix::SAME);
                }
                path.add(&Self::Known(own.base & 3).figure(), &Matrix::move_by(0., -f64::from(own.inset) * by));
            }
        }
        path
    }
}
pub fn join(number: u32) -> Join {
    match number {
        1 => Join::Bevel,
        2 => Join::Round,
        _ => Join::Miter,
    }
}
/// Every figure of a path goes around the way strokes do, so that together
/// they are never nothing.
fn whole(path: &Path) -> Path {
    let mut out = Path::default();
    for mut run in path.runs(0.01) {
        let p = &run.points;
        let area: f64 = (0..p.len()).map(|n| (p[n], p[(n + 1) % p.len()])).map(|(a, b)| a.x * b.y - a.y * b.x).sum();
        if area < 0. {
            run.points.reverse();
        }
        out.0.extend(run.points.iter().enumerate().map(|(n, p)| if n == 0 { Step::Move(*p) } else { Step::Line(*p) }));
        out.close();
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub width: f64,
    pub join: u32,
    pub miter: f64,
    pub start: End,
    pub end: End,
    /// How dashes end: 0 flat, 2 round, 3 pointed.
    pub between: u32,
    /// In widths of the line.
    pub dashes: Vec<f32>,
    pub offset: f32,
}
impl Line {
    pub fn outline(&self, path: &Path, fine: f64) -> Path {
        let width = self.width;
        let stroke = Stroke { width, cap: Cap::Butt, join: join(self.join), miter: self.miter };
        let mut out = Path::default();
        for mut run in path.runs(fine) {
            run.points.dedup();
            let mut one = Path::default();
            let mut ends = Vec::new();
            if !run.closed && run.points.len() > 1 {
                for (cap, back) in [(&self.start, true), (&self.end, false)] {
                    if back {
                        run.points.reverse();
                    }
                    if *cap != End::FLAT && let Some(place) = facing(&run) {
                        ends.push((cap, place));
                        shorten(&mut run.points, cap.inset() * width);
                    }
                    if back {
                        run.points.reverse();
                    }
                }
            } else if run.points.len() < 2 {
                continue;
            }
            draw(&mut one, &run);
            let lines = if self.dashes.is_empty() { one } else { one.dashed(f64::from(self.offset) * width, &self.dashes.iter().map(|n| f64::from(*n) * width).collect::<Vec<_>>(), fine) };
            out.add(&lines.stroked(&stroke, fine), &Matrix::SAME);
            if !self.dashes.is_empty() && self.between != 0 {
                let cap = End::Known(self.between);
                for dash in lines.runs(fine).iter_mut().filter(|dash| !dash.closed) {
                    for _ in 0..2 {
                        out.add(&facing(dash).map_or_else(Path::default, |at| cap.figure().moved(&Matrix::scale(width, width).then(&at))), &Matrix::SAME);
                        dash.points.reverse();
                    }
                }
            }
            for (cap, place) in ends {
                out.add(&whole(&cap.figure().moved(&Matrix::scale(width, width).then(&place))), &Matrix::SAME);
            }
        }
        out
    }
}
fn draw(path: &mut Path, run: &Run) {
    path.0.extend(run.points.iter().enumerate().map(|(n, p)| if n == 0 { Step::Move(*p) } else { Step::Line(*p) }));
    if run.closed {
        path.close();
    }
}
/// What puts a figure that points along y at the end of a line.
fn facing(run: &Run) -> Option<Matrix> {
    let [.., from, end] = run.points[..] else { return None };
    let (x, y) = (end.x - from.x, end.y - from.y);
    let long = libm::hypot(x, y);
    (long > 0.).then(|| Matrix { a: y / long, b: -x / long, c: x / long, d: y / long, tx: end.x, ty: end.y })
}
/// Take from the end of a line; something of it stays.
fn shorten(points: &mut Vec<Point>, mut by: f64) {
    while by > 0. && let [.., from, end] = points[..] {
        let long = libm::hypot(end.x - from.x, end.y - from.y);
        if long > by || points.len() == 2 {
            let t = (by / long).min(0.999);
            let last = points.len() - 1;
            points[last] = Point { x: end.x + (from.x - end.x) * t, y: end.y + (from.y - end.y) * t };
            return;
        }
        by -= long;
        points.pop();
    }
}
/// The dashes of a style, for ends that are flat or not.
pub fn dashes(style: u32) -> Vec<f32> {
    match style {
        1 => vec![3., 1.],
        2 => vec![1., 1.],
        3 => vec![3., 1., 1., 1.],
        4 => vec![3., 1., 1., 1., 1., 1.],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use wolfos_cocoa::paint::{Area, cover};

    use super::*;

    fn line(start: End, end: End) -> Line {
        Line { width: 4., join: 0, miter: 10., start, end, between: 0, dashes: Vec::new(), offset: 0. }
    }
    fn area(line: &Line) -> f64 {
        let mut path = Path::default();
        path.go(20., 20.);
        path.line(60., 20.);
        let mask = cover(&line.outline(&path, 0.05), false, Area::new(0, 0, 100, 40));
        mask.covers.iter().map(|&n| f64::from(n) / 255.).sum()
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 0.02 * b, "{a} is not {b}");
    }

    #[test]
    fn ends_are_added_to_a_line() {
        near(area(&line(End::FLAT, End::FLAT)), 160.);
        near(area(&line(End::Known(1), End::Known(1))), 176.);
        near(area(&line(End::Known(2), End::Known(3))), 160. + 6.28 + 4.);
        // Discs of eight: half of it lies over the line.
        near(area(&line(End::Known(0x12), End::FLAT)), 160. + 50.27 - 4. * 3.8);
        // An arrow of 8 by 6.92 at the end of a line that ends within it.
        let with = area(&line(End::FLAT, End::Known(0x14)));
        near(with, 4. * 36.4 + 27.7 - 4. * 3.32);
        let mut path = Path::default();
        path.go(20., 20.);
        path.line(60., 20.);
        let mask = |l: &Line| cover(&l.outline(&path, 0.05), false, Area::new(0, 0, 100, 40));
        assert_eq!((mask(&line(End::FLAT, End::Known(0x14))).at(60, 20), mask(&line(End::Known(0x14), End::FLAT)).at(18, 20)), (0, 0));
        assert!(mask(&line(End::FLAT, End::Known(0x14))).at(54, 17) > 200);
        // One a program made looks like the one there is.
        let own = End::Own(Rc::new(Own::arrow(2., 1.73, 0., true)));
        near(area(&line(End::FLAT, own)), with);
        let open = End::Own(Rc::new(Own::arrow(3., 3., 0., false)));
        assert!(area(&line(End::FLAT, open)) > 200.);
    }

    #[test]
    fn dashes_have_ends_too() {
        let mut one = line(End::FLAT, End::FLAT);
        one.dashes = dashes(2);
        near(area(&one), 80.);
        one.offset = 1.;
        near(area(&one), 80.);
        one.between = 3;
        near(area(&one), 80. + 10. * 4.);
    }
}
