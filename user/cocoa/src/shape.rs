//! Places and sizes, as Core Graphics has them, from the lower left corner on.

/// A place.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub at: Point,
    pub size: Size,
}
impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { at: Point { x, y }, size: Size { width, height } }
    }
    pub fn right(&self) -> f64 {
        self.at.x + self.size.width
    }
    pub fn top(&self) -> f64 {
        self.at.y + self.size.height
    }
    pub fn has(&self, p: Point) -> bool {
        (self.at.x..self.right()).contains(&p.x) && (self.at.y..self.top()).contains(&p.y)
    }
    pub fn is_empty(&self) -> bool {
        !(self.size.width > 0. && self.size.height > 0.)
    }
    /// What two have in common; nothing at all if they do not meet.
    pub fn common(&self, other: &Self) -> Self {
        let (x, y) = (self.at.x.max(other.at.x), self.at.y.max(other.at.y));
        let (right, top) = (self.right().min(other.right()), self.top().min(other.top()));
        if right <= x || top <= y { Self::default() } else { Self::new(x, y, right - x, top - y) }
    }
    /// The least that has both.
    pub fn both(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let (x, y) = (self.at.x.min(other.at.x), self.at.y.min(other.at.y));
        Self::new(x, y, self.right().max(other.right()) - x, self.top().max(other.top()) - y)
    }
    pub fn moved(&self, x: f64, y: f64) -> Self {
        Self::new(self.at.x + x, self.at.y + y, self.size.width, self.size.height)
    }
    pub fn within(&self, x: f64, y: f64) -> Self {
        Self::new(self.at.x + x, self.at.y + y, self.size.width - 2. * x, self.size.height - 2. * y)
    }
}

/// How a place moves: `x' = a x + c y + tx`, `y' = b x + d y + ty`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}
impl Matrix {
    /// It leaves all where it is.
    pub const SAME: Self = Self { a: 1., b: 0., c: 0., d: 1., tx: 0., ty: 0. };
    pub const fn move_by(tx: f64, ty: f64) -> Self {
        Self { tx, ty, ..Self::SAME }
    }
    pub const fn scale(a: f64, d: f64) -> Self {
        Self { a, d, ..Self::SAME }
    }
    pub fn turn(by: f64) -> Self {
        let (b, a) = libm::sincos(by);
        Self { a, b, c: -b, d: a, tx: 0., ty: 0. }
    }
    /// This, and then the other.
    pub fn then(&self, next: &Self) -> Self {
        Self {
            a: self.a * next.a + self.b * next.c,
            b: self.a * next.b + self.b * next.d,
            c: self.c * next.a + self.d * next.c,
            d: self.c * next.b + self.d * next.d,
            tx: self.tx * next.a + self.ty * next.c + next.tx,
            ty: self.tx * next.b + self.ty * next.d + next.ty,
        }
    }
    /// The way back; none if everything lies on one line.
    pub fn back(&self) -> Option<Self> {
        let all = self.a * self.d - self.b * self.c;
        if all == 0. || !all.is_finite() {
            return None;
        }
        Some(Self {
            a: self.d / all,
            b: -self.b / all,
            c: -self.c / all,
            d: self.a / all,
            tx: (self.c * self.ty - self.d * self.tx) / all,
            ty: (self.b * self.tx - self.a * self.ty) / all,
        })
    }
    pub fn of(&self, p: Point) -> Point {
        Point { x: self.a * p.x + self.c * p.y + self.tx, y: self.b * p.x + self.d * p.y + self.ty }
    }
    /// A length and a direction, wherever they are.
    pub fn of_size(&self, s: Size) -> Size {
        Size { width: self.a * s.width + self.c * s.height, height: self.b * s.width + self.d * s.height }
    }
    /// The least upright rectangle around what becomes of one.
    pub fn of_rect(&self, r: Rect) -> Rect {
        around([(r.at.x, r.at.y), (r.right(), r.at.y), (r.at.x, r.top()), (r.right(), r.top())].into_iter().map(|(x, y)| self.of(Point { x, y }))).unwrap_or_default()
    }
    /// How much longer lengths get, about.
    pub fn by(&self) -> f64 {
        libm::sqrt((self.a * self.d - self.b * self.c).abs())
    }
}
/// The least that has all of these.
pub fn around(all: impl IntoIterator<Item = Point>) -> Option<Rect> {
    let mut all = all.into_iter();
    let first = all.next()?;
    let (low, high) = all.fold((first, first), |(low, high), p| (Point { x: low.x.min(p.x), y: low.y.min(p.y) }, Point { x: high.x.max(p.x), y: high.y.max(p.y) }));
    Some(Rect::new(low.x, low.y, high.x - low.x, high.y - low.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let all = Matrix::turn(0.7).then(&Matrix::scale(2., -3.)).then(&Matrix::move_by(5., 6.));
        let p = all.back().unwrap().of(all.of(Point { x: 1.5, y: -2. }));
        assert!((p.x - 1.5).abs() < 1e-12 && (p.y + 2.).abs() < 1e-12);
        assert!((all.by() - libm::sqrt(6.)).abs() < 1e-12);
        assert_eq!(Matrix::scale(0., 1.).back(), None);
        assert_eq!(Matrix::scale(-1., 2.).of_rect(Rect::new(1., 1., 2., 2.)), Rect::new(-3., 2., 2., 4.));
    }

    #[test]
    fn rectangles_meet() {
        let (a, b) = (Rect::new(0., 0., 4., 4.), Rect::new(2., 3., 4., 4.));
        assert_eq!(a.common(&b), Rect::new(2., 3., 2., 1.));
        assert_eq!(a.both(&b), Rect::new(0., 0., 6., 7.));
        assert!(a.common(&b.moved(9., 0.)).is_empty() && a.has(Point { x: 0., y: 3.9 }) && !a.has(Point { x: 4., y: 0. }));
    }
}
