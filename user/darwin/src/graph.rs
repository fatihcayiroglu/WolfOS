//! Core Graphics: colours, paths, runs of colours, pictures, and what draws them.

use alloc::{rc::Rc, vec::Vec};
use core::cell::RefCell;

use crate::{
    fonts::{self, Look},
    found::{constant, one_for_all, value},
    objc::{self, Id, Own, does, keeping, keeps, kept},
    raw::get,
};
use wolfos_cocoa::{
    paint::{Area, Canvas, Colour, Colours, Mask, Paint, Way, cover},
    path::{Cap, Join, Path, Step, Stroke},
    shape::{Matrix, Point, Rect, Size},
};

// Colours, for AppKit too: `NSColor` is the same.

#[derive(Default)]
pub struct Shade {
    pub parts: RefCell<[f64; 4]>,
}
keeps!(Shade);
pub fn new_colour(colour: Colour) -> Id {
    let new = objc::create(objc::class("NSColor"), 0);
    *kept::<Shade>(new).parts.borrow_mut() = [colour.red, colour.green, colour.blue, colour.alpha];
    objc::autorelease(new)
}
pub fn colour_of(object: Id) -> Colour {
    if object.is_null() {
        return Colour::default();
    }
    let [red, green, blue, alpha] = *kept::<Shade>(object).parts.borrow();
    Colour { red, green, blue, alpha }
}

#[derive(Default)]
struct Lines(RefCell<Path>);
keeps!(Lines);
#[derive(Default)]
struct Gradient(RefCell<Colours>);
keeps!(Gradient);
#[derive(Default)]
struct Picture(RefCell<Rc<Canvas>>);
keeps!(Picture);
pub fn new_picture(canvas: Canvas) -> Id {
    let new = objc::create(objc::class("CGImage"), 0);
    *kept::<Picture>(new).0.borrow_mut() = Rc::new(canvas);
    objc::autorelease(new)
}
pub fn picture_of(object: Id) -> Rc<Canvas> {
    kept::<Picture>(object).0.borrow().clone()
}

#[derive(Clone)]
struct State {
    /// To the picture's pixels, whose first row is the upper one.
    to: Matrix,
    clip: Option<Rc<Mask>>,
    /// Upright, and all that is left of it.
    area: Option<Area>,
    fill: Colour,
    stroke: Colour,
    how: Stroke,
    dash: (f64, Vec<f64>),
    alpha: f64,
}
impl Default for State {
    fn default() -> Self {
        let black = Colour::of(0);
        Self { to: Matrix::SAME, clip: None, area: None, fill: black, stroke: black, how: Stroke::default(), dash: (0., Vec::new()), alpha: 1. }
    }
}
/// What is drawn into, and how.
pub struct Context {
    canvas: RefCell<Canvas>,
    state: RefCell<State>,
    before: RefCell<Vec<State>>,
    path: RefCell<Path>,
    text: RefCell<Matrix>,
}
impl Default for Context {
    fn default() -> Self {
        Self { canvas: RefCell::default(), state: RefCell::default(), before: RefCell::default(), path: RefCell::default(), text: RefCell::new(Matrix::SAME) }
    }
}
keeps!(Context);

pub const CLASSES: &[Own] = &[
    Own { name: "CGPath", parent: "NSObject", keeps: keeping::<Lines>(), does: does! { "copyWithZone:" crate::found::copy_is_itself; }, class_does: &[] },
    Own { name: "CGGradient", parent: "NSObject", keeps: keeping::<Gradient>(), does: &[], class_does: &[] },
    Own { name: "CGColorSpace", parent: "NSObject", keeps: None, does: &[], class_does: &[] },
    Own { name: "CGImage", parent: "NSObject", keeps: keeping::<Picture>(), does: &[], class_does: &[] },
    Own { name: "CGContext", parent: "NSObject", keeps: keeping::<Context>(), does: &[], class_does: &[] },
];

/// Fine enough for a curve, in what it is drawn at.
fn fine(to: &Matrix) -> f64 {
    0.05 / to.by().max(1e-6)
}
impl Context {
    /// Draw into this from now on, with `to` as the way to its pixels.
    pub fn begin(&self, canvas: Canvas, to: Matrix) {
        self.canvas.replace(canvas);
        self.state.replace(State { to, ..State::default() });
        self.before.borrow_mut().clear();
        self.path.replace(Path::default());
    }
    pub fn end(&self) -> Canvas {
        self.canvas.take()
    }
    pub fn save(&self) {
        let now = self.state.borrow().clone();
        self.before.borrow_mut().push(now);
    }
    pub fn restore(&self) {
        if let Some(before) = self.before.borrow_mut().pop() {
            self.state.replace(before);
        }
    }
    pub fn matrix(&self) -> Matrix {
        self.state.borrow().to
    }
    /// First `by`, and then what was before.
    pub fn move_by(&self, by: &Matrix) {
        let mut state = self.state.borrow_mut();
        state.to = by.then(&state.to);
    }
    /// What can be drawn on at all.
    fn area(&self) -> Area {
        let all = self.canvas.borrow().area();
        let state = self.state.borrow();
        let all = state.area.map_or(all, |area| area.common(&all));
        state.clip.as_ref().map_or(all, |clip| clip.area.common(&all))
    }
    /// The same, in the places that are drawn at.
    pub fn seen(&self) -> Rect {
        let area = self.area();
        let all = Rect::new(area.left.into(), area.top.into(), area.width() as f64, area.height() as f64);
        self.matrix().back().map_or(Rect::default(), |back| back.of_rect(all))
    }
    pub fn depth(&self) -> usize {
        self.before.borrow().len()
    }
    fn mask(&self, path: &Path, odd: bool) -> Mask {
        let path = path.moved(&self.matrix());
        let bounds = path.bounds().map_or(Area::default(), |r| whole_area(whole_rect(r)));
        cover(&path, odd, self.area().common(&bounds))
    }
    fn put(&self, mask: &Mask, paint: &Paint) {
        let state = self.state.borrow();
        self.canvas.borrow_mut().fill(mask, state.clip.as_ref(), paint, (state.alpha.clamp(0., 1.) * 255. + 0.5) as u32);
    }
    pub fn fill(&self, path: &Path, odd: bool, colour: Colour) {
        self.put(&self.mask(path, odd), &Paint::Plain(colour.pixel()));
    }
    pub fn fill_rect(&self, rect: Rect, colour: Colour) {
        let mut path = Path::default();
        path.rect(rect);
        self.fill(&path, false, colour);
    }
    pub fn fill_round(&self, rect: Rect, by: f64, colour: Colour) {
        let mut path = Path::default();
        path.round(rect, by);
        self.fill(&path, false, colour);
    }
    /// Along the inside of its edge, `width` wide.
    pub fn frame(&self, rect: Rect, by: f64, width: f64, colour: Colour) {
        let mut path = Path::default();
        path.round(rect.within(width / 2., width / 2.), (by - width / 2.).max(0.));
        self.stroke(&path, colour, &Stroke { width, ..Stroke::default() });
    }
    pub fn stroke(&self, path: &Path, colour: Colour, how: &Stroke) {
        let (to, dash) = {
            let state = self.state.borrow();
            (state.to, state.dash.clone())
        };
        let fine = fine(&to);
        let path = if dash.1.is_empty() { path.stroked(how, fine) } else { path.dashed(dash.0, &dash.1, fine).stroked(how, fine) };
        self.fill(&path, false, colour);
    }
    pub fn line(&self, from: (f64, f64), to: (f64, f64), width: f64, colour: Colour) {
        let mut path = Path::default();
        path.go(from.0, from.1);
        path.line(to.0, to.1);
        self.stroke(&path, colour, &Stroke { width, cap: Cap::Round, join: Join::Round, ..Stroke::default() });
    }
    pub fn clip(&self, path: &Path, odd: bool) {
        let mask = self.mask(path, odd);
        let mut state = self.state.borrow_mut();
        let new = state.clip.as_ref().map(|clip| clip.and(&mask));
        state.clip = Some(Rc::new(new.unwrap_or(mask)));
    }
    pub fn clip_rect(&self, rect: Rect) {
        let to = self.matrix();
        let r = to.of_rect(rect);
        if to.b == 0. && to.c == 0. && whole_rect(r) == r {
            let area = self.area().common(&whole_area(r));
            self.state.borrow_mut().area = Some(area);
            return;
        }
        let mut path = Path::default();
        path.rect(rect);
        self.clip(&path, false);
    }
    fn colours(&self, colours: &Colours, way: Way, on: (bool, bool)) {
        let Some(back) = self.matrix().back() else { return };
        self.put(&Mask::all(self.area()), &Paint::Colours { colours, way, on, back });
    }
    /// A picture into a rectangle, its first row at the rectangle's far side
    /// from 0, or at the near one if it is `turned`.
    pub fn picture(&self, from: &Canvas, into: Rect, turned: bool) {
        if from.width == 0 || from.height == 0 || into.is_empty() {
            return;
        }
        let (across, down) = (into.size.width / from.width as f64, into.size.height / from.height as f64);
        let own = if turned { Matrix { a: across, d: down, tx: into.at.x, ty: into.at.y, ..Matrix::SAME } } else { Matrix { a: across, d: -down, tx: into.at.x, ty: into.top(), ..Matrix::SAME } };
        let Some(back) = own.then(&self.matrix()).back() else { return };
        let mut path = Path::default();
        path.rect(into);
        self.put(&self.mask(&path, false), &Paint::Picture { from, back });
    }
    /// One letter, standing at a place, up as `way` has it.
    /// Where text goes on.
    pub fn text_at(&self) -> Point {
        let text = self.text.borrow();
        Point { x: text.tx, y: text.ty }
    }
    pub fn letter(&self, ch: char, look: Look, size: f64, at: Point, way: &Matrix, colour: Colour) {
        let to = way.then(&Matrix::move_by(at.x, at.y)).then(&self.matrix());
        if to.a == 1. && to.d == -1. && to.b == 0. && to.c == 0. && size == f64::from(look.em) {
            let (x, y) = (libm::round(to.tx) as i32, libm::round(to.ty) as i32);
            fonts::with_letter(look, ch, |letter| {
                if letter.width <= 0 {
                    return;
                }
                let (left, top) = (x + letter.left, y + letter.top);
                let area = Area::new(left, top, left + letter.width, top + (letter.mask.len() / letter.width as usize) as i32);
                self.put(&Mask { area, covers: letter.mask.clone() }, &Paint::Plain(colour.pixel()));
            });
            return;
        }
        let path = fonts::outline(look, size, ch).moved(&way.then(&Matrix::move_by(at.x, at.y)));
        self.fill(&path, false, colour);
        if look.bold {
            self.stroke(&path, colour, &Stroke { width: size / 24., join: Join::Round, ..Stroke::default() });
        }
    }
}
pub fn of(context: Id) -> &'static Context {
    kept::<Context>(context)
}

/// What it fills and strokes with.
pub fn colours(context: Id) -> (Colour, Colour) {
    let state = of(context).state.borrow();
    (state.fill, state.stroke)
}

// The functions. A program that has no context draws into nothing.

extern "C" fn release(object: Id) {
    objc::release(object);
}
extern "C" fn retain(object: Id) -> Id {
    objc::retain(object)
}
extern "C" fn colour_new(_: Id, parts: *const f64) -> Id {
    let [red, green, blue, alpha] = get(parts.cast::<[f64; 4]>());
    objc::retain(new_colour(Colour { red, green, blue, alpha }))
}
extern "C" fn colour_rgb(red: f64, green: f64, blue: f64, alpha: f64) -> Id {
    objc::retain(new_colour(Colour { red, green, blue, alpha }))
}
extern "C" fn colour_gray(white: f64, alpha: f64) -> Id {
    colour_rgb(white, white, white, alpha)
}
extern "C" fn colour_parts(colour: Id) -> *const f64 {
    kept::<Shade>(colour).parts.as_ptr().cast()
}
extern "C" fn colour_count(_: Id) -> usize {
    4
}
extern "C" fn colour_alpha(colour: Id) -> f64 {
    colour_of(colour).alpha
}
pub extern "C" fn space() -> Id {
    objc::retain(one_for_all!("CGColorSpace"))
}
extern "C" fn space_by_name(_: Id) -> Id {
    space()
}

// Matrices.

extern "C" fn matrix_make(a: f64, b: f64, c: f64, d: f64, tx: f64, ty: f64) -> Matrix {
    Matrix { a, b, c, d, tx, ty }
}
extern "C" fn matrix_move(x: f64, y: f64) -> Matrix {
    Matrix::move_by(x, y)
}
extern "C" fn matrix_scale(x: f64, y: f64) -> Matrix {
    Matrix::scale(x, y)
}
extern "C" fn matrix_turn(by: f64) -> Matrix {
    Matrix::turn(by)
}
extern "C" fn matrix_moved(m: Matrix, x: f64, y: f64) -> Matrix {
    Matrix::move_by(x, y).then(&m)
}
extern "C" fn matrix_scaled(m: Matrix, x: f64, y: f64) -> Matrix {
    Matrix::scale(x, y).then(&m)
}
extern "C" fn matrix_turned(m: Matrix, by: f64) -> Matrix {
    Matrix::turn(by).then(&m)
}
extern "C" fn matrix_then(m: Matrix, next: Matrix) -> Matrix {
    m.then(&next)
}
/// One that has no way back stays as it is, as documented.
extern "C" fn matrix_back(m: Matrix) -> Matrix {
    m.back().unwrap_or(m)
}
extern "C" fn matrix_same(a: Matrix, b: Matrix) -> bool {
    a == b
}
extern "C" fn matrix_is_none(m: Matrix) -> bool {
    m == Matrix::SAME
}
extern "C" fn point_by(p: Point, m: Matrix) -> Point {
    m.of(p)
}
extern "C" fn size_by(s: Size, m: Matrix) -> Size {
    m.of_size(s)
}
extern "C" fn rect_by(r: Rect, m: Matrix) -> Rect {
    m.of_rect(r)
}

// Rectangles.

macro_rules! of_rect {
    ($($name:ident $what:expr;)*) => { $(extern "C" fn $name(r: Rect) -> f64 { let what: fn(Rect) -> f64 = $what; what(r) })* };
}
of_rect! {
    min_x |r| r.at.x;
    max_x |r| r.right();
    mid_x |r| (r.at.x + r.right()) / 2.;
    min_y |r| r.at.y;
    max_y |r| r.top();
    mid_y |r| (r.at.y + r.top()) / 2.;
    width |r| r.size.width;
    height |r| r.size.height;
}
extern "C" fn rect_common(a: Rect, b: Rect) -> Rect {
    a.common(&b)
}
extern "C" fn rect_both(a: Rect, b: Rect) -> Rect {
    a.both(&b)
}
extern "C" fn rect_within(r: Rect, x: f64, y: f64) -> Rect {
    r.within(x, y)
}
extern "C" fn rect_moved(r: Rect, x: f64, y: f64) -> Rect {
    r.moved(x, y)
}
extern "C" fn rect_same(a: Rect, b: Rect) -> bool {
    a == b
}
extern "C" fn rect_is_empty(r: Rect) -> bool {
    r.is_empty()
}
extern "C" fn rect_has(r: Rect, p: Point) -> bool {
    r.has(p)
}
extern "C" fn rects_meet(a: Rect, b: Rect) -> bool {
    !a.common(&b).is_empty()
}
extern "C" fn point_same(a: Point, b: Point) -> bool {
    a == b
}
extern "C" fn size_same(a: Size, b: Size) -> bool {
    a == b
}
/// Of one whose edges are whole.
fn whole_area(r: Rect) -> Area {
    Area::new(r.at.x as i32, r.at.y as i32, r.right() as i32, r.top() as i32)
}
extern "C" fn whole_rect(r: Rect) -> Rect {
    let (x, y) = (libm::floor(r.at.x), libm::floor(r.at.y));
    Rect::new(x, y, libm::ceil(r.right()) - x, libm::ceil(r.top()) - y)
}

// Paths. Each function takes a matrix that may be missing.

fn by(matrix: *const Matrix) -> Matrix {
    if matrix.is_null() { Matrix::SAME } else { get(matrix) }
}
pub fn new_path(path: Path) -> Id {
    let new = objc::create(objc::class("CGPath"), 0);
    *kept::<Lines>(new).0.borrow_mut() = path;
    new
}
pub fn path_of(object: Id) -> Path {
    if object.is_null() { Path::default() } else { kept::<Lines>(object).0.borrow().clone() }
}
/// Add steps to a path.
fn more(object: Id, matrix: *const Matrix, what: impl FnOnce(&mut Path)) {
    if object.is_null() {
        return;
    }
    let mut path = kept::<Lines>(object).0.borrow_mut();
    let matrix = by(matrix);
    // What goes on from where the path is needs that place as the caller sees it.
    let mut own = Path::default();
    let here = path.here().zip(matrix.back()).map(|(here, back)| back.of(here));
    own.0.extend(here.map(Step::Move));
    let first = own.0.len();
    what(&mut own);
    own.0.drain(..first);
    path.add(&own, &matrix);
}
extern "C" fn path_new() -> Id {
    new_path(Path::default())
}
extern "C" fn path_copy(object: Id) -> Id {
    new_path(path_of(object))
}
extern "C" fn path_copy_by(object: Id, matrix: *const Matrix) -> Id {
    new_path(path_of(object).moved(&by(matrix)))
}
extern "C" fn path_with_rect(r: Rect, matrix: *const Matrix) -> Id {
    let new = path_new();
    path_rect(new, matrix, r);
    new
}
extern "C" fn path_with_oval(r: Rect, matrix: *const Matrix) -> Id {
    let new = path_new();
    path_oval(new, matrix, r);
    new
}
extern "C" fn path_go(path: Id, matrix: *const Matrix, x: f64, y: f64) {
    more(path, matrix, |path| path.go(x, y));
}
extern "C" fn path_line(path: Id, matrix: *const Matrix, x: f64, y: f64) {
    more(path, matrix, |path| path.line(x, y));
}
extern "C" fn path_curve(path: Id, matrix: *const Matrix, ax: f64, ay: f64, bx: f64, by: f64, x: f64, y: f64) {
    more(path, matrix, |path| path.curve(Point { x: ax, y: ay }, Point { x: bx, y: by }, Point { x, y }));
}
extern "C" fn path_bow(path: Id, matrix: *const Matrix, ax: f64, ay: f64, x: f64, y: f64) {
    more(path, matrix, |path| path.bow(Point { x: ax, y: ay }, Point { x, y }));
}
extern "C" fn path_rect(path: Id, matrix: *const Matrix, r: Rect) {
    more(path, matrix, |path| path.rect(r));
}
extern "C" fn path_oval(path: Id, matrix: *const Matrix, r: Rect) {
    more(path, matrix, |path| path.oval(r));
}
extern "C" fn path_arc(path: Id, matrix: *const Matrix, x: f64, y: f64, radius: f64, from: f64, to: f64, clockwise: bool) {
    more(path, matrix, |path| path.arc(Point { x, y }, radius, from, to, clockwise));
}
extern "C" fn path_close(path: Id) {
    if !path.is_null() {
        kept::<Lines>(path).0.borrow_mut().close();
    }
}
extern "C" fn path_add(path: Id, matrix: *const Matrix, other: Id) {
    let other = path_of(other);
    more(path, matrix, |path| path.0.extend(other.0));
}
extern "C" fn path_is_empty(path: Id) -> bool {
    path_of(path).is_empty()
}
extern "C" fn path_bounds(path: Id) -> Rect {
    path_of(path).bounds().unwrap_or(Rect::new(f64::INFINITY, f64::INFINITY, 0., 0.))
}
extern "C" fn path_here(path: Id) -> Point {
    path_of(path).here().unwrap_or_default()
}
extern "C" fn path_has(path: Id, matrix: *const Matrix, p: Point, odd: bool) -> bool {
    let p = by(matrix).of(p);
    let area = Area::new(0, 0, 1, 1);
    cover(&path_of(path).moved(&Matrix::move_by(0.5 - p.x, 0.5 - p.y)), odd, area).at(0, 0) > 127
}
fn cap(n: i32) -> Cap {
    match n {
        1 => Cap::Round,
        2 => Cap::Square,
        _ => Cap::Butt,
    }
}
fn join(n: i32) -> Join {
    match n {
        1 => Join::Round,
        2 => Join::Bevel,
        _ => Join::Miter,
    }
}
fn lengths(at: *const f64, count: usize) -> Vec<f64> {
    if at.is_null() { Vec::new() } else { (0..count).map(|n| get(at.wrapping_add(n))).collect() }
}
extern "C" fn path_dashed(path: Id, matrix: *const Matrix, phase: f64, all: *const f64, count: usize) -> Id {
    new_path(path_of(path).dashed(phase, &lengths(all, count), 0.05).moved(&by(matrix)))
}
extern "C" fn path_stroked(path: Id, matrix: *const Matrix, width: f64, cap: i32, join: i32, miter: f64) -> Id {
    new_path(path_of(path).stroked(&Stroke { width, cap: self::cap(cap), join: self::join(join), miter }, 0.05).moved(&by(matrix)))
}

// Runs of colours.

extern "C" fn gradient_new(_: Id, parts: *const f64, places: *const f64, count: usize) -> Id {
    let new = objc::create(objc::class("CGGradient"), 0);
    let mut all: Vec<(f64, Colour)> = (0..count).map(|n| {
        let [red, green, blue, alpha] = get(parts.cast::<[f64; 4]>().wrapping_add(n));
        let place = if places.is_null() { n as f64 / count.saturating_sub(1).max(1) as f64 } else { get(places.wrapping_add(n)) };
        (place, Colour { red, green, blue, alpha })
    }).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    kept::<Gradient>(new).0.replace(Colours(all));
    new
}
extern "C" fn gradient_line(context: Id, gradient: Id, from: Point, to: Point, on: u32) {
    of(context).colours(&kept::<Gradient>(gradient).0.borrow(), Way::Line(from, to), (on & 1 != 0, on & 2 != 0));
}
extern "C" fn gradient_circles(context: Id, gradient: Id, from: Point, a: f64, to: Point, b: f64, on: u32) {
    of(context).colours(&kept::<Gradient>(gradient).0.borrow(), Way::Circles(from, a, to, b), (on & 1 != 0, on & 2 != 0));
}

// Contexts.

extern "C" fn save(context: Id) {
    of(context).save();
}
extern "C" fn restore(context: Id) {
    of(context).restore();
}
extern "C" fn context_matrix(context: Id) -> Matrix {
    of(context).matrix()
}
extern "C" fn context_by(context: Id, by: Matrix) {
    of(context).move_by(&by);
}
extern "C" fn context_move(context: Id, x: f64, y: f64) {
    of(context).move_by(&Matrix::move_by(x, y));
}
extern "C" fn context_scale(context: Id, x: f64, y: f64) {
    of(context).move_by(&Matrix::scale(x, y));
}
extern "C" fn context_turn(context: Id, by: f64) {
    of(context).move_by(&Matrix::turn(by));
}
extern "C" fn fill_rgb(context: Id, red: f64, green: f64, blue: f64, alpha: f64) {
    of(context).state.borrow_mut().fill = Colour { red, green, blue, alpha };
}
extern "C" fn stroke_rgb(context: Id, red: f64, green: f64, blue: f64, alpha: f64) {
    of(context).state.borrow_mut().stroke = Colour { red, green, blue, alpha };
}
extern "C" fn fill_gray(context: Id, white: f64, alpha: f64) {
    fill_rgb(context, white, white, white, alpha);
}
extern "C" fn stroke_gray(context: Id, white: f64, alpha: f64) {
    stroke_rgb(context, white, white, white, alpha);
}
pub extern "C" fn fill_with(context: Id, colour: Id) {
    of(context).state.borrow_mut().fill = colour_of(colour);
}
pub extern "C" fn stroke_with(context: Id, colour: Id) {
    of(context).state.borrow_mut().stroke = colour_of(colour);
}
extern "C" fn set_alpha(context: Id, alpha: f64) {
    of(context).state.borrow_mut().alpha = alpha;
}
extern "C" fn set_width(context: Id, width: f64) {
    of(context).state.borrow_mut().how.width = width;
}
extern "C" fn set_cap(context: Id, n: i32) {
    of(context).state.borrow_mut().how.cap = cap(n);
}
extern "C" fn set_join(context: Id, n: i32) {
    of(context).state.borrow_mut().how.join = join(n);
}
extern "C" fn set_miter(context: Id, miter: f64) {
    of(context).state.borrow_mut().how.miter = miter;
}
extern "C" fn set_dash(context: Id, phase: f64, all: *const f64, count: usize) {
    of(context).state.borrow_mut().dash = (phase, lengths(all, count));
}
fn steps(context: Id, what: impl FnOnce(&mut Path)) {
    what(&mut of(context).path.borrow_mut());
}
extern "C" fn begin_path(context: Id) {
    steps(context, |path| path.0.clear());
}
extern "C" fn close_path(context: Id) {
    steps(context, Path::close);
}
extern "C" fn go(context: Id, x: f64, y: f64) {
    steps(context, |path| path.go(x, y));
}
extern "C" fn line(context: Id, x: f64, y: f64) {
    steps(context, |path| path.line(x, y));
}
extern "C" fn curve(context: Id, ax: f64, ay: f64, bx: f64, by: f64, x: f64, y: f64) {
    steps(context, |path| path.curve(Point { x: ax, y: ay }, Point { x: bx, y: by }, Point { x, y }));
}
extern "C" fn arc(context: Id, x: f64, y: f64, radius: f64, from: f64, to: f64, clockwise: i32) {
    steps(context, |path| path.arc(Point { x, y }, radius, from, to, clockwise != 0));
}
extern "C" fn add_rect(context: Id, r: Rect) {
    steps(context, |path| path.rect(r));
}
extern "C" fn add_oval(context: Id, r: Rect) {
    steps(context, |path| path.oval(r));
}
extern "C" fn add_path(context: Id, other: Id) {
    let other = path_of(other);
    steps(context, |path| path.0.extend(other.0));
}
fn paint(context: Id, fill: Option<bool>, stroke: bool) {
    let it = of(context);
    let path = it.path.take();
    let (with, line, how) = {
        let state = it.state.borrow();
        (state.fill, state.stroke, state.how)
    };
    if let Some(odd) = fill {
        it.fill(&path, odd, with);
    }
    if stroke {
        it.stroke(&path, line, &how);
    }
}
extern "C" fn fill_path(context: Id) {
    paint(context, Some(false), false);
}
extern "C" fn fill_path_odd(context: Id) {
    paint(context, Some(true), false);
}
extern "C" fn stroke_path(context: Id) {
    paint(context, None, true);
}
/// 0 fill, 1 fill what is inside an odd number of times, 2 stroke, 3 and 4 both.
extern "C" fn draw_path(context: Id, how: i32) {
    paint(context, [Some(false), Some(true), None, Some(false), Some(true)].get(how as usize).copied().flatten(), (2..5).contains(&how));
}
fn clip_by(context: Id, odd: bool) {
    let it = of(context);
    let path = it.path.take();
    it.clip(&path, odd);
}
extern "C" fn clip(context: Id) {
    clip_by(context, false);
}
extern "C" fn clip_odd(context: Id) {
    clip_by(context, true);
}
extern "C" fn clip_to(context: Id, r: Rect) {
    of(context).clip_rect(r);
}
pub extern "C" fn fill_one(context: Id, r: Rect) {
    let colour = of(context).state.borrow().fill;
    of(context).fill_rect(r, colour);
}
pub extern "C" fn stroke_one(context: Id, r: Rect) {
    let width = of(context).state.borrow().how.width;
    stroke_wide(context, r, width);
}
extern "C" fn stroke_wide(context: Id, r: Rect, width: f64) {
    let (colour, how) = {
        let state = of(context).state.borrow();
        (state.stroke, state.how)
    };
    let mut path = Path::default();
    path.rect(r);
    of(context).stroke(&path, colour, &Stroke { width, ..how });
}
extern "C" fn fill_oval(context: Id, r: Rect) {
    let colour = of(context).state.borrow().fill;
    let mut path = Path::default();
    path.oval(r);
    of(context).fill(&path, false, colour);
}
extern "C" fn stroke_oval(context: Id, r: Rect) {
    let (colour, how) = {
        let state = of(context).state.borrow();
        (state.stroke, state.how)
    };
    let mut path = Path::default();
    path.oval(r);
    of(context).stroke(&path, colour, &how);
}
/// Nothing is there any more, not even white.
extern "C" fn clear_rect(context: Id, r: Rect) {
    let it = of(context);
    let area = whole_area(whole_rect(it.matrix().of_rect(r))).common(&it.area());
    it.canvas.borrow_mut().set(area, 0);
}
extern "C" fn clip_bounds(context: Id) -> Rect {
    of(context).seen()
}
extern "C" fn text_matrix(context: Id) -> Matrix {
    *of(context).text.borrow()
}
extern "C" fn set_text_matrix(context: Id, to: Matrix) {
    of(context).text.replace(to);
}
extern "C" fn draw_picture(context: Id, into: Rect, picture: Id) {
    if !picture.is_null() {
        of(context).picture(&picture_of(picture), into, false);
    }
}
extern "C" fn picture_width(picture: Id) -> usize {
    picture_of(picture).width
}
extern "C" fn picture_height(picture: Id) -> usize {
    picture_of(picture).height
}
pub fn find_name(name: &str) -> Option<*const ()> {
    if let Some(name) = name.strip_prefix("_kCGColorSpace") {
        return Some(constant(&alloc::format!("kCGColorSpace{name}")));
    }
    Some(match name.strip_prefix("_CG").or_else(|| name.strip_prefix("_NS").filter(|name| !name.starts_with("Color")))? {
        "ColorCreate" => colour_new as *const (),
        "ColorCreateGenericRGB" | "ColorCreateSRGB" => colour_rgb as *const (),
        "ColorCreateGenericGray" => colour_gray as *const (),
        "ColorGetComponents" => colour_parts as *const (),
        "ColorGetNumberOfComponents" => colour_count as *const (),
        "ColorGetAlpha" => colour_alpha as *const (),
        "ColorSpaceCreateWithName" => space_by_name as *const (),
        "ColorSpaceCreateDeviceRGB" => space as *const (),
        "ColorRelease" | "ColorSpaceRelease" | "PathRelease" | "GradientRelease" | "ContextRelease" | "ImageRelease" => release as *const (),
        "ColorRetain" | "ColorSpaceRetain" | "PathRetain" | "GradientRetain" | "ContextRetain" | "ImageRetain" => retain as *const (),
        "AffineTransformIdentity" => value(Matrix::SAME),
        "AffineTransformMake" => matrix_make as *const (),
        "AffineTransformMakeTranslation" => matrix_move as *const (),
        "AffineTransformMakeScale" => matrix_scale as *const (),
        "AffineTransformMakeRotation" => matrix_turn as *const (),
        "AffineTransformTranslate" => matrix_moved as *const (),
        "AffineTransformScale" => matrix_scaled as *const (),
        "AffineTransformRotate" => matrix_turned as *const (),
        "AffineTransformConcat" => matrix_then as *const (),
        "AffineTransformInvert" => matrix_back as *const (),
        "AffineTransformEqualToTransform" => matrix_same as *const (),
        "AffineTransformIsIdentity" => matrix_is_none as *const (),
        "PointApplyAffineTransform" => point_by as *const (),
        "SizeApplyAffineTransform" => size_by as *const (),
        "RectApplyAffineTransform" => rect_by as *const (),
        "PointZero" | "ZeroPoint" => value(Point::default()),
        "SizeZero" | "ZeroSize" => value(Size::default()),
        "RectZero" | "ZeroRect" => value(Rect::default()),
        "RectGetMinX" => min_x as *const (),
        "RectGetMaxX" => max_x as *const (),
        "RectGetMidX" => mid_x as *const (),
        "RectGetMinY" => min_y as *const (),
        "RectGetMaxY" => max_y as *const (),
        "RectGetMidY" => mid_y as *const (),
        "RectGetWidth" => width as *const (),
        "RectGetHeight" => height as *const (),
        "RectIntersection" | "IntersectionRect" => rect_common as *const (),
        "RectUnion" | "UnionRect" => rect_both as *const (),
        "RectInset" | "InsetRect" => rect_within as *const (),
        "RectOffset" | "OffsetRect" => rect_moved as *const (),
        "RectEqualToRect" | "EqualRects" => rect_same as *const (),
        "RectIsEmpty" | "IsEmptyRect" => rect_is_empty as *const (),
        "RectContainsPoint" => rect_has as *const (),
        // The program has the point first.
        "PointInRect" => point_in as *const (),
        "RectIntersectsRect" | "IntersectsRect" => rects_meet as *const (),
        "RectIntegral" | "IntegralRect" => whole_rect as *const (),
        "PointEqualToPoint" | "EqualPoints" => point_same as *const (),
        "SizeEqualToSize" | "EqualSizes" => size_same as *const (),
        "PathCreateMutable" => path_new as *const (),
        "PathCreateCopy" | "PathCreateMutableCopy" => path_copy as *const (),
        "PathCreateCopyByTransformingPath" | "PathCreateMutableCopyByTransformingPath" => path_copy_by as *const (),
        "PathCreateWithRect" => path_with_rect as *const (),
        "PathCreateWithEllipseInRect" => path_with_oval as *const (),
        "PathMoveToPoint" => path_go as *const (),
        "PathAddLineToPoint" => path_line as *const (),
        "PathAddCurveToPoint" => path_curve as *const (),
        "PathAddQuadCurveToPoint" => path_bow as *const (),
        "PathAddRect" => path_rect as *const (),
        "PathAddEllipseInRect" => path_oval as *const (),
        "PathAddArc" => path_arc as *const (),
        "PathAddPath" => path_add as *const (),
        "PathCloseSubpath" => path_close as *const (),
        "PathIsEmpty" => path_is_empty as *const (),
        "PathGetBoundingBox" => path_bounds as *const (),
        "PathGetCurrentPoint" => path_here as *const (),
        "PathContainsPoint" => path_has as *const (),
        "PathCreateCopyByDashingPath" => path_dashed as *const (),
        "PathCreateCopyByStrokingPath" => path_stroked as *const (),
        "GradientCreateWithColorComponents" => gradient_new as *const (),
        "ContextDrawLinearGradient" => gradient_line as *const (),
        "ContextDrawRadialGradient" => gradient_circles as *const (),
        "ContextSaveGState" => save as *const (),
        "ContextRestoreGState" => restore as *const (),
        "ContextGetCTM" => context_matrix as *const (),
        "ContextConcatCTM" => context_by as *const (),
        "ContextTranslateCTM" => context_move as *const (),
        "ContextScaleCTM" => context_scale as *const (),
        "ContextRotateCTM" => context_turn as *const (),
        "ContextSetRGBFillColor" => fill_rgb as *const (),
        "ContextSetRGBStrokeColor" => stroke_rgb as *const (),
        "ContextSetGrayFillColor" => fill_gray as *const (),
        "ContextSetGrayStrokeColor" => stroke_gray as *const (),
        "ContextSetFillColorWithColor" => fill_with as *const (),
        "ContextSetStrokeColorWithColor" => stroke_with as *const (),
        "ContextSetAlpha" => set_alpha as *const (),
        "ContextSetLineWidth" => set_width as *const (),
        "ContextSetLineCap" => set_cap as *const (),
        "ContextSetLineJoin" => set_join as *const (),
        "ContextSetMiterLimit" => set_miter as *const (),
        "ContextSetLineDash" => set_dash as *const (),
        "ContextBeginPath" => begin_path as *const (),
        "ContextClosePath" => close_path as *const (),
        "ContextMoveToPoint" => go as *const (),
        "ContextAddLineToPoint" => line as *const (),
        "ContextAddCurveToPoint" => curve as *const (),
        "ContextAddArc" => arc as *const (),
        "ContextAddRect" => add_rect as *const (),
        "ContextAddEllipseInRect" => add_oval as *const (),
        "ContextAddPath" => add_path as *const (),
        "ContextFillPath" => fill_path as *const (),
        "ContextEOFillPath" => fill_path_odd as *const (),
        "ContextStrokePath" => stroke_path as *const (),
        "ContextDrawPath" => draw_path as *const (),
        "ContextClip" => clip as *const (),
        "ContextEOClip" => clip_odd as *const (),
        "ContextClipToRect" => clip_to as *const (),
        "ContextFillRect" => fill_one as *const (),
        "ContextStrokeRect" => stroke_one as *const (),
        "ContextStrokeRectWithWidth" => stroke_wide as *const (),
        "ContextFillEllipseInRect" => fill_oval as *const (),
        "ContextStrokeEllipseInRect" => stroke_oval as *const (),
        "ContextClearRect" => clear_rect as *const (),
        "ContextGetClipBoundingBox" => clip_bounds as *const (),
        "ContextGetTextMatrix" => text_matrix as *const (),
        "ContextSetTextMatrix" => set_text_matrix as *const (),
        "ContextDrawImage" => draw_picture as *const (),
        "ImageGetWidth" => picture_width as *const (),
        "ImageGetHeight" => picture_height as *const (),
        _ => return None,
    })
}
extern "C" fn point_in(p: Point, r: Rect) -> bool {
    r.has(p)
}
