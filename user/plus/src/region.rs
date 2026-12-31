//! Areas as GDI+ has them: made of rectangles and paths, and turned into
//! pixels when they are used.

use alloc::{rc::Rc, vec, vec::Vec};

use wolfos_cocoa::paint::{Area, Mask};
use wolfos_cocoa::path::{Path, Step};
use wolfos_cocoa::shape::{Matrix, Rect};

use crate::path::{Field, Shape, around, field};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    Instead,
    Both,
    Either,
    One,
    Without,
    /// What is new, without what was there.
    Only,
}
impl How {
    pub fn of(number: u32) -> Option<Self> {
        [Self::Instead, Self::Both, Self::Either, Self::One, Self::Without, Self::Only].get(number as usize).copied()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Region {
    #[default]
    All,
    Nothing,
    Rect(Field),
    Path(Rc<Shape>),
    Mix(How, Rc<Region>, Rc<Region>),
}
/// What GDI+ says of an area without an end.
pub const ENDLESS: Field = field(-4194304., -4194304., 8388608., 8388608.);

impl Region {
    pub fn with(self, new: Self, how: How) -> Self {
        use How::*;
        use Region::*;
        match (how, self, new) {
            (Instead, _, new) | (Both | Only, All, new) if how != Only => new,
            (Both, old, All) | (Either | One | Without, old, Nothing) => old,
            (Both | Without, Nothing, _) | (Both, _, Nothing) | (Without, _, All) | (Only, All, _) | (Only, _, Nothing) => Nothing,
            (Either, All, _) | (Either, _, All) => All,
            (Either | One | Only, Nothing, new) => new,
            (Both, Rect(a), Rect(b)) => match common(a, b) {
                Some(r) => Rect(r),
                None => Nothing,
            },
            (how, old, new) => Mix(how, Rc::new(old), Rc::new(new)),
        }
    }
    pub fn turned(&self, by: &Matrix) -> Self {
        match self {
            Self::Rect(r) if by.b == 0. && by.c == 0. => {
                let r = by.of_rect(fine(*r));
                Self::Rect(field(r.at.x as f32, r.at.y as f32, r.size.width as f32, r.size.height as f32))
            }
            Self::Rect(r) => {
                let mut shape = Shape::default();
                shape.rect(*r);
                shape.turned(by);
                Self::Path(Rc::new(shape))
            }
            Self::Path(shape) => {
                let mut shape = (**shape).clone();
                shape.turned(by);
                Self::Path(Rc::new(shape))
            }
            Self::Mix(how, a, b) => Self::Mix(*how, Rc::new(a.turned(by)), Rc::new(b.turned(by))),
            other => other.clone(),
        }
    }
    /// The least rectangle, as far as it is known without its pixels.
    pub fn bounds(&self) -> Field {
        match self {
            Self::All => ENDLESS,
            Self::Nothing => Field::default(),
            Self::Rect(r) => *r,
            Self::Path(shape) => shape.bounds(&Matrix::SAME),
            Self::Mix(how, a, b) => {
                let (a, b) = (a.bounds(), b.bounds());
                match how {
                    How::Both => common(a, b).unwrap_or_default(),
                    How::Without => a,
                    How::Only | How::Instead => b,
                    How::Either | How::One if empty(a) => b,
                    How::Either | How::One if empty(b) => a,
                    How::Either | How::One => around(&[a, b].map(|r| [crate::path::spot(r.x, r.y), crate::path::spot(r.x + r.width, r.y + r.height)]).concat()),
                }
            }
        }
    }
    /// Which pixels of a part of a picture are in it: those whose middle is.
    /// None: all of them.
    pub fn mask(&self, by: &Matrix, area: Area) -> Option<Mask> {
        let nothing = Mask { area: Area { right: area.left, bottom: area.top, ..area }, covers: Vec::new() };
        Some(match self {
            Self::All => return None,
            Self::Nothing => nothing,
            Self::Rect(r) => {
                let mut path = Path::default();
                path.rect(fine(*r));
                hits(&path.moved(by), false, area)
            }
            Self::Path(shape) => hits(&shape.path(by), !shape.winding, area),
            Self::Mix(how, a, b) => {
                let one = |r: &Self| r.mask(by, area).unwrap_or_else(|| Mask::all(area));
                let (a, b) = (one(a), one(b));
                let covers = (area.top..area.bottom).flat_map(|y| (area.left..area.right).map(move |x| (x, y))).map(|(x, y)| {
                    let (a, b) = (a.at(x, y) != 0, b.at(x, y) != 0);
                    let inside = match how {
                        How::Instead => b,
                        How::Both => a && b,
                        How::Either => a || b,
                        How::One => a != b,
                        How::Without => a && !b,
                        How::Only => b && !a,
                    };
                    if inside { 255 } else { 0 }
                });
                Mask { area, covers: covers.collect() }
            }
        })
    }
    /// The pixels in it as rectangles, rows that are alike in one.
    pub fn rects(&self, by: &Matrix) -> Vec<Area> {
        let b = self.turned(by).bounds();
        let whole = |n: f32| (n.clamp(-32768., 32767.)) as i32;
        let area = Area::new(whole(b.x) - 1, whole(b.y) - 1, whole(b.x + b.width) + 1, whole(b.y + b.height) + 1);
        // An area without an end, or a larger one than any picture is, is only told of roughly.
        if area.width() * area.height() > 1 << 26 {
            return if empty(b) { Vec::new() } else { vec![area] };
        }
        self.mask(by, area).map_or_else(|| vec![area], |mask| pieces(&mask))
    }
}
pub fn pieces(mask: &Mask) -> Vec<Area> {
    let mut all: Vec<Area> = Vec::new();
    let mut above = 0..0;
    for y in mask.area.top..mask.area.bottom {
        let from = all.len();
        let mut x = mask.area.left;
        while x < mask.area.right {
            let Some(left) = (x..mask.area.right).find(|&x| mask.at(x, y) != 0) else { break };
            x = (left..mask.area.right).find(|&x| mask.at(x, y) == 0).unwrap_or(mask.area.right);
            all.push(Area::new(left, y, x, y + 1));
        }
        let same = |a: &Area, b: &Area| (a.left, a.right, a.bottom) == (b.left, b.right, b.top);
        if !above.is_empty() && above.len() == all.len() - from && all[above.clone()].iter().zip(&all[from..]).all(|(a, b)| same(a, b)) {
            all[above.clone()].iter_mut().for_each(|a| a.bottom += 1);
            all.truncate(from);
        } else {
            above = from..all.len();
        }
    }
    all
}
fn empty(r: Field) -> bool {
    r.width <= 0. || r.height <= 0.
}
pub fn common(a: Field, b: Field) -> Option<Field> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let r = field(x, y, (a.x + a.width).min(b.x + b.width) - x, (a.y + a.height).min(b.y + b.height) - y);
    (!empty(r)).then_some(r)
}
pub fn fine(r: Field) -> Rect {
    Rect::new(r.x.into(), r.y.into(), r.width.into(), r.height.into())
}

/// Which pixels have their middle in a path: hard edges.
pub fn hits(path: &Path, odd: bool, area: Area) -> Mask {
    let mut edges = Vec::new();
    let (mut top, mut bottom) = (f64::MAX, f64::MIN);
    for run in path.runs(0.1) {
        let points = &run.points;
        for n in 0..points.len() {
            let (a, b) = (points[n], points[(n + 1) % points.len()]);
            if a.y != b.y && [a.x, a.y, b.x, b.y].iter().all(|n| n.is_finite()) {
                edges.push((a, b));
                (top, bottom) = (top.min(a.y).min(b.y), bottom.max(a.y).max(b.y));
            }
        }
    }
    let limit = |n: f64| libm::floor(n.clamp(-1e9, 1e9)) as i32;
    let area = if edges.is_empty() { Area { right: area.left, bottom: area.top, ..area } } else { area.common(&Area::new(area.left, limit(top), area.right, limit(bottom).saturating_add(1))) };
    let width = area.width();
    let mut covers = vec![0; width * area.height()];
    let mut cuts: Vec<(f64, i32)> = Vec::new();
    for (y, row) in (area.top..area.bottom).zip(covers.chunks_mut(width.max(1))) {
        let middle = f64::from(y) + 0.5;
        cuts.clear();
        cuts.extend(edges.iter().filter(|(a, b)| (a.y <= middle) != (b.y <= middle)).map(|(a, b)| (a.x + (middle - a.y) / (b.y - a.y) * (b.x - a.x), if a.y < b.y { 1 } else { -1 })));
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut around = 0;
        for pair in cuts.windows(2) {
            around += pair[0].1;
            if if odd { around % 2 != 0 } else { around != 0 } {
                let at = |x: f64| (libm::ceil(x - 0.5).clamp(-1e9, 1e9) as i32).clamp(area.left, area.right) - area.left;
                let (from, to) = (at(pair[0].0), at(pair[1].0));
                if from < to {
                    row[from as usize..to as usize].fill(255);
                }
            }
        }
    }
    Mask { area, covers }
}

/// The pixels a line without a width goes through, both ends too.
pub fn thin(path: &Path, area: Area) -> Mask {
    let Some(b) = path.bounds() else { return Mask { area: Area { right: area.left, bottom: area.top, ..area }, covers: Vec::new() } };
    let limit = |n: f64| libm::floor(n.clamp(-1e9, 1e9)) as i32;
    let area = area.common(&Area::new(limit(b.at.x), limit(b.at.y), limit(b.right()) + 1, limit(b.top()) + 1));
    let mut mask = Mask { area, covers: vec![0; area.width() * area.height()] };
    let mut dot = |x: f64, y: f64| {
        let (x, y) = (limit(x), limit(y));
        if x >= area.left && x < area.right && y >= area.top && y < area.bottom {
            mask.covers[(y - area.top) as usize * area.width() + (x - area.left) as usize] = 255;
        }
    };
    for run in path.runs(0.1) {
        let count = run.points.len();
        for n in 0..if run.closed { count } else { count.saturating_sub(1) } {
            let (a, b) = (run.points[n], run.points[(n + 1) % count]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let steps = libm::ceil(dx.abs().max(dy.abs()));
            // Nobody has a picture that wide.
            if !steps.is_finite() || steps > 1e5 {
                continue;
            }
            for i in 0..=steps as i32 {
                let t = if steps == 0. { 0. } else { f64::from(i) / steps };
                dot(a.x + dx * t, a.y + dy * t);
            }
        }
    }
    mask
}
/// Whether there is anything to draw between the points at all.
pub fn is_dot(path: &Path) -> bool {
    !path.0.iter().any(|s| matches!(s, Step::Line(_) | Step::Curve(..)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::spot;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Region {
        Region::Rect(field(x, y, w, h))
    }
    const HALF: Matrix = Matrix::move_by(0.5, 0.5);

    #[test]
    fn regions_are_put_together() {
        let (a, b) = (rect(0., 0., 4., 4.), rect(2., 2., 4., 4.));
        assert_eq!(a.clone().with(b.clone(), How::Both), rect(2., 2., 2., 2.));
        assert_eq!(a.clone().with(rect(9., 9., 1., 1.), How::Both), Region::Nothing);
        assert_eq!(Region::All.with(a.clone(), How::Both), a);
        assert_eq!(Region::All.with(a.clone(), How::Only), Region::Nothing);
        assert_eq!(a.clone().with(b.clone(), How::Instead), b);
        assert_eq!(Region::All.with(a.clone(), How::Either), Region::All);
        let count = |how| a.clone().with(b.clone(), how).rects(&Matrix::SAME).iter().map(|r| r.width() * r.height()).sum::<usize>();
        assert_eq!([How::Either, How::One, How::Without, How::Only].map(count), [28, 24, 12, 12]);
        assert_eq!(a.clone().with(b.clone(), How::Either).bounds(), field(0., 0., 6., 6.));
        assert_eq!(a.with(b, How::Either).rects(&Matrix::SAME), [Area::new(0, 0, 4, 2), Area::new(0, 2, 6, 4), Area::new(2, 4, 6, 6)]);
        assert_eq!(Region::All.rects(&Matrix::SAME).len(), 1);
        assert!(Region::Nothing.rects(&Matrix::SAME).is_empty());
        assert_eq!(rect(1., 1., 2., 2.).turned(&Matrix::scale(2., 3.)), rect(2., 3., 4., 6.));
    }

    #[test]
    fn hard_edges_have_whole_pixels() {
        let area = Area::new(0, 0, 8, 8);
        let mut path = Path::default();
        path.rect(Rect::new(1., 1., 3., 2.));
        // Pixels counted from their middle and from their corner are the same ones.
        for by in [Matrix::SAME, HALF] {
            let mask = hits(&path.moved(&by), false, area);
            assert_eq!(mask.covers.iter().filter(|n| **n != 0).count(), 6);
            assert_eq!((mask.at(1, 1), mask.at(3, 2), mask.at(4, 2), mask.at(3, 3)), (255, 255, 0, 0));
        }
        let mut path = Path::default();
        path.go(1., 1.);
        path.line(4., 4.);
        let mask = thin(&path.moved(&HALF), area);
        assert_eq!((1..=4).map(|n| u32::from(mask.at(n, n))).sum::<u32>(), 4 * 255);
        assert_eq!(mask.covers.iter().filter(|n| **n != 0).count(), 4);
        let mut shape = Shape::default();
        shape.lines(&[spot(0., 0.), spot(1e30, 1e30)]);
        assert!(thin(&shape.path(&Matrix::SAME), area).covers.iter().all(|n| *n == 0));
    }
}
