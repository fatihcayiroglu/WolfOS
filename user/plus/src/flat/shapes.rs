//! Matrices, paths and regions.

use alloc::{rc::Rc, vec::Vec};

use wolfos_cocoa::shape::{Matrix, Point};

use super::drawing::Graphics;
use super::brushes::Pen;
use super::words::{Family, Shaped};
use super::*;
use crate::path::{CLOSE, Field, MARKER, START, Shape, Spot, field, outline, spot};
use crate::region::{How, Region, common};
use crate::text::Format;

pub const SAME: Matrix = Matrix::SAME;
impl Known for Matrix { const KIND: u32 = 0x4d61_7472; }
impl Known for Shape { const KIND: u32 = 0x5368_6170; }
impl Known for Region { const KIND: u32 = 0x5265_6769; }

pub type Whole = [i32; 4];
pub fn as_field(r: Whole) -> Field {
    let [x, y, w, h] = r.map(|n| n as f32);
    field(x, y, w, h)
}
/// The least whole rectangle around.
pub fn as_whole(r: Field) -> Whole {
    let (left, top) = (libm::floorf(r.x), libm::floorf(r.y));
    [left as i32, top as i32, (libm::ceilf(r.x + r.width) - left) as i32, (libm::ceilf(r.y + r.height) - top) as i32]
}
pub fn spots(from: *const Spot, count: i32) -> Result<Vec<Spot>, u32> {
    list(from, count).map(<[Spot]>::to_vec)
}
pub fn spots_i(from: *const [i32; 2], count: i32) -> Result<Vec<Spot>, u32> {
    Ok(list(from, count)?.iter().map(|p| spot(p[0] as f32, p[1] as f32)).collect())
}
pub fn matrix(all: [f32; 6]) -> Matrix {
    let [a, b, c, d, tx, ty] = all.map(f64::from);
    Matrix { a, b, c, d, tx, ty }
}
/// A new one before the old one, or after it.
pub fn follow(old: &mut Matrix, new: Matrix, order: u32) -> Done {
    *old = match order {
        0 => new.then(old),
        1 => old.then(&new),
        _ => return Err(INVALID),
    };
    Ok(())
}
pub fn turn(degrees: f32) -> Matrix {
    Matrix::turn(f64::from(degrees) * core::f64::consts::PI / 180.)
}
pub fn maybe_matrix(at: Its<Matrix>) -> Result<Matrix, u32> {
    if at.is_null() { Ok(SAME) } else { on(at).copied() }
}
/// Only directions and lengths.
fn flat_of(m: &Matrix) -> Matrix {
    Matrix { tx: 0., ty: 0., ..*m }
}
fn each(m: &Matrix, points: *mut Spot, count: i32) -> Done {
    let new: Vec<Spot> = spots(points, count)?.iter().map(|p| Spot::of(m.of(p.fine()))).collect();
    if new.is_empty() { Err(INVALID) } else { give(&new, points) }
}
fn each_i(m: &Matrix, points: *mut [i32; 2], count: i32) -> Done {
    let round = |n: f64| libm::floor(n + 0.5) as i32;
    let new: Vec<[i32; 2]> = spots_i(points, count)?.iter().map(|p| m.of(p.fine())).map(|p| [round(p.x), round(p.y)]).collect();
    if new.is_empty() { Err(INVALID) } else { give(&new, points) }
}
/// What turns a rectangle into three corners.
fn onto(r: Field, to: &[Spot]) -> Result<Matrix, u32> {
    let [a, b, c] = to else { return Err(INVALID) };
    let (a, b, c) = (a.fine(), b.fine(), c.fine());
    let across = Matrix { a: b.x - a.x, b: b.y - a.y, c: c.x - a.x, d: c.y - a.y, tx: a.x, ty: a.y };
    let unit = Matrix { a: r.width.into(), d: r.height.into(), tx: r.x.into(), ty: r.y.into(), ..SAME };
    Ok(unit.back().ok_or(INVALID)?.then(&across))
}

flat! {
    fn GdipCreateMatrix(to: *mut Its<Matrix>) { make(to, SAME)?; }
    fn GdipCreateMatrix2(a: f32, b: f32, c: f32, d: f32, x: f32, y: f32, to: *mut Its<Matrix>) { make(to, matrix([a, b, c, d, x, y]))?; }
    fn GdipCreateMatrix3(from: *const Field, points: *const Spot, to: *mut Its<Matrix>) { make(to, onto(get(from)?, list(points, 3)?)?)?; }
    fn GdipCreateMatrix3I(from: *const Whole, points: *const [i32; 2], to: *mut Its<Matrix>) { make(to, onto(as_field(get(from)?), &spots_i(points, 3)?)?)?; }
    fn GdipCloneMatrix(from: Its<Matrix>, to: *mut Its<Matrix>) { make(to, *on(from)?)?; }
    fn GdipDeleteMatrix(at: Its<Matrix>) { end(at)?; }
    fn GdipSetMatrixElements(at: Its<Matrix>, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) { *on(at)? = matrix([a, b, c, d, x, y]); }
    fn GdipGetMatrixElements(at: Its<Matrix>, to: *mut [f32; 6]) { let m = on(at)?; put(to, [m.a, m.b, m.c, m.d, m.tx, m.ty].map(|n| n as f32))?; }
    fn GdipMultiplyMatrix(at: Its<Matrix>, by: Its<Matrix>, order: u32) { let by = *on(by)?; follow(on(at)?, by, order)?; }
    fn GdipTranslateMatrix(at: Its<Matrix>, x: f32, y: f32, order: u32) { follow(on(at)?, Matrix::move_by(x.into(), y.into()), order)?; }
    fn GdipScaleMatrix(at: Its<Matrix>, x: f32, y: f32, order: u32) { follow(on(at)?, Matrix::scale(x.into(), y.into()), order)?; }
    fn GdipRotateMatrix(at: Its<Matrix>, angle: f32, order: u32) { follow(on(at)?, turn(angle), order)?; }
    fn GdipShearMatrix(at: Its<Matrix>, x: f32, y: f32, order: u32) { follow(on(at)?, Matrix { c: x.into(), b: y.into(), ..SAME }, order)?; }
    fn GdipInvertMatrix(at: Its<Matrix>) { let m = on(at)?; *m = m.back().ok_or(INVALID)?; }
    fn GdipTransformMatrixPoints(at: Its<Matrix>, points: *mut Spot, count: i32) { each(on(at)?, points, count)?; }
    fn GdipTransformMatrixPointsI(at: Its<Matrix>, points: *mut [i32; 2], count: i32) { each_i(on(at)?, points, count)?; }
    fn GdipVectorTransformMatrixPoints(at: Its<Matrix>, points: *mut Spot, count: i32) { each(&flat_of(on(at)?), points, count)?; }
    fn GdipVectorTransformMatrixPointsI(at: Its<Matrix>, points: *mut [i32; 2], count: i32) { each_i(&flat_of(on(at)?), points, count)?; }
    fn GdipIsMatrixInvertible(at: Its<Matrix>, to: *mut i32) { put(to, on(at)?.back().is_some().into())?; }
    fn GdipIsMatrixIdentity(at: Its<Matrix>, to: *mut i32) { put(to, (*on(at)? == SAME).into())?; }
    fn GdipIsMatrixEqual(a: Its<Matrix>, b: Its<Matrix>, to: *mut i32) { put(to, (*on(a)? == *on(b)?).into())?; }
}

/// GraphicsPathData
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PathData {
    count: i32,
    points: *mut Spot,
    kinds: *mut u8,
}
fn mode(shape: &Shape) -> u32 {
    shape.winding.into()
}
fn made_of(points: Vec<Spot>, kinds: &[u8], fill: u32) -> Result<Shape, u32> {
    let mut kinds = kinds.to_vec();
    if fill > 1 || kinds.iter().any(|k| matches!(k & 7, 2 | 4..)) {
        return Err(INVALID);
    }
    if let Some(first) = kinds.first_mut() {
        *first = START;
    }
    Ok(Shape { points, kinds, winding: fill == 1, fresh: false })
}
fn through(shape: &mut Shape, points: Vec<Spot>, tension: f32, closed: bool, from: i32, count: i32) -> Done {
    let (from, count) = (usize::try_from(from).map_err(|_| INVALID)?, usize::try_from(count).map_err(|_| INVALID)?);
    if shape.through(&points, tension, closed, from, count) { Ok(()) } else { Err(INVALID) }
}
fn polygon(shape: &mut Shape, points: &[Spot]) -> Done {
    if points.len() < 3 {
        return Err(INVALID);
    }
    shape.polygon(points);
    Ok(())
}
fn curves(shape: &mut Shape, points: &[Spot]) -> Done {
    if shape.curves(points) { Ok(()) } else { Err(INVALID) }
}
fn inside(shape: &Shape, p: Point) -> bool {
    let path = shape.path(&Matrix::move_by(-p.x + 0.5, -p.y + 0.5));
    crate::region::hits(&path, !shape.winding, wolfos_cocoa::paint::Area::new(0, 0, 1, 1)).at(0, 0) != 0
}
/// All of a pen's line, as a figure that can be filled.
fn wide(shape: &Shape, pen: &Pen, by: &Matrix, fine: f64) -> Shape {
    Shape::from_path(&pen.outline(&shape.path(&SAME), fine).moved(by), true)
}
fn bounds(at: Its<Shape>, by: Its<Matrix>, pen: Its<Pen>) -> Result<Field, u32> {
    let (shape, by) = (on(at)?, maybe_matrix(by)?);
    let r = shape.bounds(&by);
    if pen.is_null() || shape.points.is_empty() {
        return Ok(r);
    }
    let more = (on(pen)?.width * by.by() as f32).max(1.) / 2.;
    Ok(field(r.x - more, r.y - more, r.width + 2. * more, r.height + 2. * more))
}

flat! {
    fn GdipCreatePath(fill: u32, to: *mut Its<Shape>) { make(to, made_of(Vec::new(), &[], fill)?)?; }
    fn GdipCreatePath2(points: *const Spot, kinds: *const u8, count: i32, fill: u32, to: *mut Its<Shape>) { make(to, made_of(spots(points, count)?, list(kinds, count)?, fill)?)?; }
    fn GdipCreatePath2I(points: *const [i32; 2], kinds: *const u8, count: i32, fill: u32, to: *mut Its<Shape>) { make(to, made_of(spots_i(points, count)?, list(kinds, count)?, fill)?)?; }
    fn GdipClonePath(from: Its<Shape>, to: *mut Its<Shape>) { make(to, on(from)?.clone())?; }
    fn GdipDeletePath(at: Its<Shape>) { end(at)?; }
    fn GdipResetPath(at: Its<Shape>) { *on(at)? = Shape::default(); }
    fn GdipGetPointCount(at: Its<Shape>, to: *mut i32) { put(to, on(at)?.points.len() as i32)?; }
    fn GdipGetPathTypes(at: Its<Shape>, to: *mut u8, count: i32) { let s = on(at)?; if (count as usize) < s.kinds.len() { return Err(TOO_SMALL) } give(&s.kinds, to)?; }
    fn GdipGetPathPoints(at: Its<Shape>, to: *mut Spot, count: i32) { let s = on(at)?; if (count as usize) < s.points.len() { return Err(TOO_SMALL) } give(&s.points, to)?; }
    fn GdipGetPathPointsI(at: Its<Shape>, to: *mut [i32; 2], count: i32) {
        let s = on(at)?;
        if (count as usize) < s.points.len() { return Err(TOO_SMALL) }
        let all: Vec<[i32; 2]> = s.points.iter().map(|p| [p.x, p.y].map(|n| libm::floorf(n + 0.5) as i32)).collect();
        give(&all, to)?;
    }
    fn GdipGetPathData(at: Its<Shape>, to: *mut PathData) {
        let (s, to) = (on(at)?, get(to)?);
        if (to.count as usize) < s.points.len() { return Err(TOO_SMALL) }
        give(&s.points, to.points)?;
        give(&s.kinds, to.kinds)?;
    }
    fn GdipGetPathFillMode(at: Its<Shape>, to: *mut u32) { put(to, mode(on(at)?))?; }
    fn GdipSetPathFillMode(at: Its<Shape>, fill: u32) { on(at)?.winding = fill == 1; }
    fn GdipStartPathFigure(at: Its<Shape>) { on(at)?.fresh = true; }
    fn GdipClosePathFigure(at: Its<Shape>) { on(at)?.close(); }
    fn GdipClosePathFigures(at: Its<Shape>) { on(at)?.close_all(); }
    fn GdipSetPathMarker(at: Its<Shape>) { if let Some(k) = on(at)?.kinds.last_mut() { *k |= MARKER; } }
    fn GdipClearPathMarkers(at: Its<Shape>) { on(at)?.kinds.iter_mut().for_each(|k| *k &= !MARKER); }
    fn GdipReversePath(at: Its<Shape>) { on(at)?.reverse(); }
    fn GdipGetPathLastPoint(at: Its<Shape>, to: *mut Spot) { put(to, *on(at)?.points.last().ok_or(INVALID)?)?; }
    fn GdipAddPathLine(at: Its<Shape>, x: f32, y: f32, x2: f32, y2: f32) { on(at)?.lines(&[spot(x, y), spot(x2, y2)]); }
    fn GdipAddPathLineI(at: Its<Shape>, x: i32, y: i32, x2: i32, y2: i32) { on(at)?.lines(&[spot(x as f32, y as f32), spot(x2 as f32, y2 as f32)]); }
    fn GdipAddPathLine2(at: Its<Shape>, points: *const Spot, count: i32) { on(at)?.lines(&spots(points, count)?); }
    fn GdipAddPathLine2I(at: Its<Shape>, points: *const [i32; 2], count: i32) { on(at)?.lines(&spots_i(points, count)?); }
    fn GdipAddPathArc(at: Its<Shape>, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) { on(at)?.arc(field(x, y, w, h), start, sweep); }
    fn GdipAddPathArcI(at: Its<Shape>, x: i32, y: i32, w: i32, h: i32, start: f32, sweep: f32) { on(at)?.arc(as_field([x, y, w, h]), start, sweep); }
    fn GdipAddPathBezier(at: Its<Shape>, x: f32, y: f32, x2: f32, y2: f32, x3: f32, y3: f32, x4: f32, y4: f32) { curves(on(at)?, &[spot(x, y), spot(x2, y2), spot(x3, y3), spot(x4, y4)])?; }
    fn GdipAddPathBezierI(at: Its<Shape>, x: i32, y: i32, x2: i32, y2: i32, x3: i32, y3: i32, x4: i32, y4: i32) { curves(on(at)?, &[[x, y], [x2, y2], [x3, y3], [x4, y4]].map(|[x, y]| spot(x as f32, y as f32)))?; }
    fn GdipAddPathBeziers(at: Its<Shape>, points: *const Spot, count: i32) { curves(on(at)?, &spots(points, count)?)?; }
    fn GdipAddPathBeziersI(at: Its<Shape>, points: *const [i32; 2], count: i32) { curves(on(at)?, &spots_i(points, count)?)?; }
    fn GdipAddPathCurve(at: Its<Shape>, points: *const Spot, count: i32) { through(on(at)?, spots(points, count)?, 0.5, false, 0, count - 1)?; }
    fn GdipAddPathCurveI(at: Its<Shape>, points: *const [i32; 2], count: i32) { through(on(at)?, spots_i(points, count)?, 0.5, false, 0, count - 1)?; }
    fn GdipAddPathCurve2(at: Its<Shape>, points: *const Spot, count: i32, tension: f32) { through(on(at)?, spots(points, count)?, tension, false, 0, count - 1)?; }
    fn GdipAddPathCurve2I(at: Its<Shape>, points: *const [i32; 2], count: i32, tension: f32) { through(on(at)?, spots_i(points, count)?, tension, false, 0, count - 1)?; }
    fn GdipAddPathCurve3(at: Its<Shape>, points: *const Spot, count: i32, from: i32, pieces: i32, tension: f32) { through(on(at)?, spots(points, count)?, tension, false, from, pieces)?; }
    fn GdipAddPathCurve3I(at: Its<Shape>, points: *const [i32; 2], count: i32, from: i32, pieces: i32, tension: f32) { through(on(at)?, spots_i(points, count)?, tension, false, from, pieces)?; }
    fn GdipAddPathClosedCurve(at: Its<Shape>, points: *const Spot, count: i32) { through(on(at)?, spots(points, count)?, 0.5, true, 0, count)?; }
    fn GdipAddPathClosedCurveI(at: Its<Shape>, points: *const [i32; 2], count: i32) { through(on(at)?, spots_i(points, count)?, 0.5, true, 0, count)?; }
    fn GdipAddPathClosedCurve2(at: Its<Shape>, points: *const Spot, count: i32, tension: f32) { through(on(at)?, spots(points, count)?, tension, true, 0, count)?; }
    fn GdipAddPathClosedCurve2I(at: Its<Shape>, points: *const [i32; 2], count: i32, tension: f32) { through(on(at)?, spots_i(points, count)?, tension, true, 0, count)?; }
    fn GdipAddPathRectangle(at: Its<Shape>, x: f32, y: f32, w: f32, h: f32) { on(at)?.rect(field(x, y, w, h)); }
    fn GdipAddPathRectangleI(at: Its<Shape>, x: i32, y: i32, w: i32, h: i32) { on(at)?.rect(as_field([x, y, w, h])); }
    fn GdipAddPathRectangles(at: Its<Shape>, from: *const Field, count: i32) { let s = on(at)?; list(from, count)?.iter().for_each(|r| s.rect(*r)); }
    fn GdipAddPathRectanglesI(at: Its<Shape>, from: *const Whole, count: i32) { let s = on(at)?; list(from, count)?.iter().for_each(|r| s.rect(as_field(*r))); }
    fn GdipAddPathEllipse(at: Its<Shape>, x: f32, y: f32, w: f32, h: f32) { on(at)?.oval(field(x, y, w, h)); }
    fn GdipAddPathEllipseI(at: Its<Shape>, x: i32, y: i32, w: i32, h: i32) { on(at)?.oval(as_field([x, y, w, h])); }
    fn GdipAddPathPie(at: Its<Shape>, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) { on(at)?.pie(field(x, y, w, h), start, sweep); }
    fn GdipAddPathPieI(at: Its<Shape>, x: i32, y: i32, w: i32, h: i32, start: f32, sweep: f32) { on(at)?.pie(as_field([x, y, w, h]), start, sweep); }
    fn GdipAddPathPolygon(at: Its<Shape>, points: *const Spot, count: i32) { polygon(on(at)?, &spots(points, count)?)?; }
    fn GdipAddPathPolygonI(at: Its<Shape>, points: *const [i32; 2], count: i32) { polygon(on(at)?, &spots_i(points, count)?)?; }
    fn GdipAddPathPath(at: Its<Shape>, more: Its<Shape>, connects: i32) { let more = on(more)?.clone(); on(at)?.add(&more, connects != 0); }
    fn GdipAddPathString(at: Its<Shape>, text: *const u16, count: i32, family: Its<Family>, style: i32, em: f32, place: *const Field, format: Its<Format>) {
        let text = Shaped::of(units(text, count)?, on(family)?, style as u32, em, get(place)?, format)?;
        on(at)?.add(&text.figure(), false);
    }
    fn GdipAddPathStringI(at: Its<Shape>, text: *const u16, count: i32, family: Its<Family>, style: i32, em: f32, place: *const Whole, format: Its<Format>) {
        let text = Shaped::of(units(text, count)?, on(family)?, style as u32, em, as_field(get(place)?), format)?;
        on(at)?.add(&text.figure(), false);
    }
    fn GdipFlattenPath(at: Its<Shape>, by: Its<Matrix>, fine: f32) { let s = on(at)?; *s = s.flat(&maybe_matrix(by)?, f64::from(fine).max(0.01)); }
    fn GdipWindingModeOutline(at: Its<Shape>, by: Its<Matrix>, _fine: f32) { let s = on(at)?; s.turned(&maybe_matrix(by)?); *s = outline(s); }
    fn GdipWidenPath(at: Its<Shape>, pen: Its<Pen>, by: Its<Matrix>, fine: f32) { let s = on(at)?; *s = wide(s, on(pen)?, &maybe_matrix(by)?, f64::from(fine).max(0.01)); }
    fn GdipTransformPath(at: Its<Shape>, by: Its<Matrix>) { on(at)?.turned(&maybe_matrix(by)?); }
    fn GdipGetPathWorldBounds(at: Its<Shape>, to: *mut Field, by: Its<Matrix>, pen: Its<Pen>) { put(to, bounds(at, by, pen)?)?; }
    fn GdipGetPathWorldBoundsI(at: Its<Shape>, to: *mut Whole, by: Its<Matrix>, pen: Its<Pen>) { put(to, as_whole(bounds(at, by, pen)?))?; }
    fn GdipIsVisiblePathPoint(at: Its<Shape>, x: f32, y: f32, _on: Its<Graphics>, to: *mut i32) { put(to, inside(on(at)?, spot(x, y).fine()).into())?; }
    fn GdipIsVisiblePathPointI(at: Its<Shape>, x: i32, y: i32, _on: Its<Graphics>, to: *mut i32) { put(to, inside(on(at)?, spot(x as f32, y as f32).fine()).into())?; }
    fn GdipIsOutlineVisiblePathPoint(at: Its<Shape>, x: f32, y: f32, pen: Its<Pen>, _on: Its<Graphics>, to: *mut i32) { put(to, inside(&wide(on(at)?, on(pen)?, &SAME, 0.1), spot(x, y).fine()).into())?; }
    fn GdipIsOutlineVisiblePathPointI(at: Its<Shape>, x: i32, y: i32, pen: Its<Pen>, _on: Its<Graphics>, to: *mut i32) { put(to, inside(&wide(on(at)?, on(pen)?, &SAME, 0.1), spot(x as f32, y as f32).fine()).into())?; }
}

/// Goes through a path figure by figure: which one is next, and where it is.
pub struct Walk {
    shape: Shape,
    figure: usize,
    mark: usize,
    kind: usize,
}
impl Known for Walk { const KIND: u32 = 0x5761_6c6b; }
impl Walk {
    fn next(&mut self) -> Option<(usize, usize, bool)> {
        let kinds = &self.shape.kinds;
        let from = self.figure;
        if from >= kinds.len() {
            return None;
        }
        let end = (from + 1..kinds.len()).find(|&n| kinds[n] & 7 == START).unwrap_or(kinds.len());
        (self.figure, self.kind) = (end, from);
        Some((from, end - 1, kinds[end - 1] & CLOSE != 0))
    }
    fn next_mark(&mut self) -> Option<(usize, usize)> {
        let kinds = &self.shape.kinds;
        let from = self.mark;
        if from >= kinds.len() {
            return None;
        }
        let end = (from..kinds.len()).find(|&n| kinds[n] & MARKER != 0).unwrap_or(kinds.len() - 1);
        self.mark = end + 1;
        Some((from, end))
    }
    fn part(&self, from: usize, to: usize) -> Shape {
        Shape { points: self.shape.points[from..=to].to_vec(), kinds: self.shape.kinds[from..=to].to_vec(), winding: self.shape.winding, fresh: false }
    }
}
flat! {
    fn GdipCreatePathIter(to: *mut Its<Walk>, path: Its<Shape>) { let shape = if path.is_null() { Shape::default() } else { on(path)?.clone() }; make(to, Walk { shape, figure: 0, mark: 0, kind: 0 })?; }
    fn GdipDeletePathIter(at: Its<Walk>) { end(at)?; }
    fn GdipPathIterRewind(at: Its<Walk>) { let w = on(at)?; (w.figure, w.mark, w.kind) = (0, 0, 0); }
    fn GdipPathIterGetCount(at: Its<Walk>, to: *mut i32) { put(to, on(at)?.shape.points.len() as i32)?; }
    fn GdipPathIterGetSubpathCount(at: Its<Walk>, to: *mut i32) { put(to, on(at)?.shape.kinds.iter().filter(|k| **k & 7 == START).count() as i32)?; }
    fn GdipPathIterHasCurve(at: Its<Walk>, to: *mut i32) { put(to, on(at)?.shape.kinds.iter().any(|k| k & 7 == 3).into())?; }
    fn GdipPathIterIsValid(at: Its<Walk>, to: *mut i32) { on(at)?; put(to, 1)?; }
    fn GdipPathIterNextSubpath(at: Its<Walk>, count: *mut i32, from: *mut i32, to: *mut i32, closed: *mut i32) {
        let found = on(at)?.next();
        put(count, found.map_or(0, |f| (f.1 - f.0 + 1) as i32))?;
        if let Some((a, b, c)) = found { put(from, a as i32)?; put(to, b as i32)?; put(closed, c.into())?; }
    }
    fn GdipPathIterNextSubpathPath(at: Its<Walk>, count: *mut i32, path: Its<Shape>, closed: *mut i32) {
        let w = on(at)?;
        let found = w.next();
        put(count, found.map_or(0, |f| (f.1 - f.0 + 1) as i32))?;
        if let Some((a, b, c)) = found { put(closed, c.into())?; if !path.is_null() { *on(path)? = w.part(a, b); } }
    }
    fn GdipPathIterNextMarker(at: Its<Walk>, count: *mut i32, from: *mut i32, to: *mut i32) {
        let found = on(at)?.next_mark();
        put(count, found.map_or(0, |f| (f.1 - f.0 + 1) as i32))?;
        if let Some((a, b)) = found { put(from, a as i32)?; put(to, b as i32)?; }
    }
    fn GdipPathIterNextMarkerPath(at: Its<Walk>, count: *mut i32, path: Its<Shape>) {
        let w = on(at)?;
        let found = w.next_mark();
        put(count, found.map_or(0, |f| (f.1 - f.0 + 1) as i32))?;
        if let (Some((a, b)), false) = (found, path.is_null()) { *on(path)? = w.part(a, b); }
    }
    fn GdipPathIterNextPathType(at: Its<Walk>, count: *mut i32, kind: *mut u8, from: *mut i32, to: *mut i32) {
        let w = on(at)?;
        // Within the figure that was found last.
        let last = w.figure;
        let start = if w.shape.kinds.get(w.kind).is_some_and(|k| k & 7 == START) { w.kind + 1 } else { w.kind };
        if start >= last { put(count, 0)?; return Ok(()) }
        let what = w.shape.kinds[start] & 7;
        let end = (start..last).find(|&n| w.shape.kinds[n] & 7 != what).unwrap_or(last);
        put(kind, what)?;
        put(from, start as i32 - 1)?;
        put(to, end as i32 - 1)?;
        put(count, (end - start + 1) as i32)?;
        w.kind = end;
    }
    fn GdipPathIterCopyData(at: Its<Walk>, count: *mut i32, points: *mut Spot, kinds: *mut u8, from: i32, to: i32) {
        let w = on(at)?;
        if from < 0 || to < from || to as usize >= w.shape.points.len() { put(count, 0)?; return Ok(()) }
        let part = w.part(from as usize, to as usize);
        give(&part.points, points)?;
        give(&part.kinds, kinds)?;
        put(count, part.points.len() as i32)?;
    }
    fn GdipPathIterEnumerate(at: Its<Walk>, count: *mut i32, points: *mut Spot, kinds: *mut u8, room: i32) {
        let s = &on(at)?.shape;
        let n = s.points.len().min(room.max(0) as usize);
        give(&s.points[..n], points)?;
        give(&s.kinds[..n], kinds)?;
        put(count, n as i32)?;
    }
}

#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> Word;
    fn CombineRgn(to: Word, a: Word, b: Word, how: i32) -> i32;
    fn GetRegionData(region: Word, bytes: u32, to: *mut u32) -> u32;
    fn DeleteObject(object: Word) -> i32;
}
fn mix(at: Its<Region>, new: Region, how: u32) -> Done {
    let how = How::of(how).ok_or(INVALID)?;
    let r = on(at)?;
    *r = core::mem::take(r).with(new, how);
    Ok(())
}
/// A path as an area.
pub fn filled(shape: &Shape) -> Region {
    if shape.points.is_empty() { Region::Nothing } else { Region::Path(Rc::new(shape.clone())) }
}
/// An area of GDI's as one of these.
pub fn from_gdi(region: Word) -> Result<Region, u32> {
    // SAFETY: a region of the program's; the room is as large as it said.
    let bytes = unsafe { GetRegionData(region, 0, ptr::null_mut()) };
    if bytes < 32 {
        return Err(INVALID);
    }
    let mut all = alloc::vec![0u32; bytes as usize / 4 + 1];
    unsafe { GetRegionData(region, bytes, all.as_mut_ptr()) };
    let mut shape = Shape { winding: true, ..Shape::default() };
    for r in all[8..].chunks_exact(4).take(all[2] as usize) {
        let [l, t, r, b] = [0, 1, 2, 3].map(|n| r[n] as i32);
        shape.rect(as_field([l, t, r - l, b - t]));
    }
    Ok(match shape.points.as_slice() {
        [] => Region::Nothing,
        [a, _, c, _] => Region::Rect(field(a.x, a.y, c.x - a.x, c.y - a.y)),
        _ => Region::Path(Rc::new(shape)),
    })
}
/// To know whether two are the same: their pixels.
fn pixels(r: &Region) -> Vec<wolfos_cocoa::paint::Area> {
    r.rects(&SAME)
}
flat! {
    fn GdipCreateRegion(to: *mut Its<Region>) { make(to, Region::All)?; }
    fn GdipCreateRegionRect(r: *const Field, to: *mut Its<Region>) { make(to, Region::Rect(get(r)?))?; }
    fn GdipCreateRegionRectI(r: *const Whole, to: *mut Its<Region>) { make(to, Region::Rect(as_field(get(r)?)))?; }
    fn GdipCreateRegionPath(path: Its<Shape>, to: *mut Its<Region>) { make(to, filled(on(path)?))?; }
    fn GdipCreateRegionHrgn(region: Word, to: *mut Its<Region>) { make(to, from_gdi(region)?)?; }
    fn GdipCloneRegion(from: Its<Region>, to: *mut Its<Region>) { make(to, on(from)?.clone())?; }
    fn GdipDeleteRegion(at: Its<Region>) { end(at)?; }
    fn GdipSetInfinite(at: Its<Region>) { *on(at)? = Region::All; }
    fn GdipSetEmpty(at: Its<Region>) { *on(at)? = Region::Nothing; }
    fn GdipCombineRegionRect(at: Its<Region>, r: *const Field, how: u32) { mix(at, Region::Rect(get(r)?), how)?; }
    fn GdipCombineRegionRectI(at: Its<Region>, r: *const Whole, how: u32) { mix(at, Region::Rect(as_field(get(r)?)), how)?; }
    fn GdipCombineRegionPath(at: Its<Region>, path: Its<Shape>, how: u32) { mix(at, filled(on(path)?), how)?; }
    fn GdipCombineRegionRegion(at: Its<Region>, other: Its<Region>, how: u32) { let other = on(other)?.clone(); mix(at, other, how)?; }
    fn GdipTranslateRegion(at: Its<Region>, x: f32, y: f32) { let r = on(at)?; *r = r.turned(&Matrix::move_by(x.into(), y.into())); }
    fn GdipTranslateRegionI(at: Its<Region>, x: i32, y: i32) { let r = on(at)?; *r = r.turned(&Matrix::move_by(x.into(), y.into())); }
    fn GdipTransformRegion(at: Its<Region>, by: Its<Matrix>) { let r = on(at)?; *r = r.turned(on(by)?); }
    fn GdipGetRegionBounds(at: Its<Region>, _on: Its<Graphics>, to: *mut Field) { put(to, on(at)?.bounds())?; }
    fn GdipGetRegionBoundsI(at: Its<Region>, _on: Its<Graphics>, to: *mut Whole) { put(to, as_whole(on(at)?.bounds()))?; }
    fn GdipGetRegionHRgn(at: Its<Region>, graphics: Its<Graphics>, to: *mut Word) {
        let r = on(at)?;
        // No region at all stands for one without an end.
        if *r == Region::All { put(to, 0)?; return Ok(()) }
        let by = if graphics.is_null() { SAME } else { on(graphics)?.device() };
        // SAFETY: regions made here.
        unsafe {
            let whole = CreateRectRgn(0, 0, 0, 0);
            for a in r.rects(&by) {
                let one = CreateRectRgn(a.left, a.top, a.right, a.bottom);
                CombineRgn(whole, whole, one, 2);
                DeleteObject(one);
            }
            put(to, whole)?;
        }
    }
    fn GdipIsEmptyRegion(at: Its<Region>, _on: Its<Graphics>, to: *mut i32) { let r = on(at)?; put(to, (*r != Region::All && pixels(r).is_empty()).into())?; }
    fn GdipIsInfiniteRegion(at: Its<Region>, _on: Its<Graphics>, to: *mut i32) { put(to, (*on(at)? == Region::All).into())?; }
    fn GdipIsEqualRegion(a: Its<Region>, b: Its<Region>, _on: Its<Graphics>, to: *mut i32) { let (a, b) = (on(a)?, on(b)?); put(to, (a == b || pixels(a) == pixels(b)).into())?; }
    fn GdipIsVisibleRegionPoint(at: Its<Region>, x: f32, y: f32, _on: Its<Graphics>, to: *mut i32) { put(to, has(on(at)?, x, y).into())?; }
    fn GdipIsVisibleRegionPointI(at: Its<Region>, x: i32, y: i32, _on: Its<Graphics>, to: *mut i32) { put(to, has(on(at)?, x as f32, y as f32).into())?; }
    fn GdipIsVisibleRegionRect(at: Its<Region>, x: f32, y: f32, w: f32, h: f32, _on: Its<Graphics>, to: *mut i32) { put(to, touches(on(at)?, field(x, y, w, h)).into())?; }
    fn GdipIsVisibleRegionRectI(at: Its<Region>, x: i32, y: i32, w: i32, h: i32, _on: Its<Graphics>, to: *mut i32) { put(to, touches(on(at)?, as_field([x, y, w, h])).into())?; }
    fn GdipGetRegionScansCount(at: Its<Region>, to: *mut u32, by: Its<Matrix>) { put(to, on(at)?.rects(&maybe_matrix(by)?).len() as u32)?; }
    fn GdipGetRegionScans(at: Its<Region>, to: *mut Field, count: *mut i32, by: Its<Matrix>) {
        let all: Vec<Field> = on(at)?.rects(&maybe_matrix(by)?).iter().map(|a| as_field([a.left, a.top, a.right - a.left, a.bottom - a.top])).collect();
        if !to.is_null() { give(&all, to)?; }
        put(count, all.len() as i32)?;
    }
    fn GdipGetRegionScansI(at: Its<Region>, to: *mut Whole, count: *mut i32, by: Its<Matrix>) {
        let all: Vec<Whole> = on(at)?.rects(&maybe_matrix(by)?).iter().map(|a| [a.left, a.top, a.right - a.left, a.bottom - a.top]).collect();
        if !to.is_null() { give(&all, to)?; }
        put(count, all.len() as i32)?;
    }
}
pub fn has(r: &Region, x: f32, y: f32) -> bool {
    r.mask(&Matrix::move_by(0.5 - f64::from(x), 0.5 - f64::from(y)), wolfos_cocoa::paint::Area::new(0, 0, 1, 1)).is_none_or(|m| m.at(0, 0) != 0)
}
pub fn touches(r: &Region, place: Field) -> bool {
    match r {
        Region::All => true,
        Region::Rect(r) => common(*r, place).is_some(),
        _ => common(r.bounds(), place).is_some() && !r.clone().with(Region::Rect(place), How::Both).rects(&SAME).is_empty(),
    }
}
