//! Core Graphics: paths, colours, pictures, and contexts that are painted in
//! (ADR-0560). What is worked out is in `wolfos-cocoa`; here is how a program
//! calls it. Objects count who needs them as all others here do.

use alloc::{rc::Rc, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    letters::Fonts,
    paint::{Area, Canvas, Clip, Colour, Colours, Mask, Paint, Way, cover},
    path::{Cap, Join, Path, Step, Stroke},
    shape::{Matrix, Point, Rect, Size},
};

use crate::{
    found::{self, list, number, text::shown},
    lock::Shared,
    objc::{self, Id, Own, does, keeping, keeps, kept, send},
    raw::{get, maybe, put},
    sys::sys,
};

pub mod letters;

/// The fonts, for one thread at a time.
pub static FONTS: Shared<Fonts> = Shared::new(Fonts::new(read_fonts));

/// The collection is a device of WolfLinux's.
fn read_fonts(at: u64, to: &mut [u8]) -> bool {
    let Ok(file) = sys!(2, c"/dev/wolf-fonts".as_ptr(), 0x8_0000, 0) else { return false };
    let mut done = 0;
    while done < to.len() {
        match sys!(17, file, to[done..].as_mut_ptr(), to.len() - done, at + done as u64) {
            Ok(0) | Err(_) => break,
            Ok(count) => done += count as usize,
        }
    }
    let _ = sys!(3, file);
    done == to.len()
}

#[derive(Default)]
pub struct Shape(pub RefCell<Path>);
keeps!(Shape);
#[derive(Default)]
struct Ink(Cell<Colour>);
keeps!(Ink);
#[derive(Default)]
struct Run(RefCell<Colours>);
keeps!(Run);
/// Which way colours are written: how many parts besides alpha.
#[derive(Default)]
struct Space(Cell<usize>);
keeps!(Space);
#[derive(Default)]
struct Image(RefCell<Option<Rc<Canvas>>>);
keeps!(Image);
#[derive(Default)]
struct Bytes(RefCell<Vec<u8>>);
keeps!(Bytes);

#[derive(Clone)]
struct State {
    /// To the picture's pixels, whose first row is the upper one.
    by: Matrix,
    clip: Clip,
    fill: Colour,
    stroke: Colour,
    line: Stroke,
    dash: (f64, Vec<f64>),
    alpha: f64,
    font: Option<(wolfos_cocoa::letters::Look, usize)>,
    /// How letters are drawn: filled, by a line, both, or not at all.
    mode: i32,
    /// What is thrown by all that is painted: how far, how soft, and its colour.
    shade: Option<(Size, f64, Colour)>,
}
/// Where it is painted.
pub struct Context {
    canvas: RefCell<Rc<RefCell<Canvas>>>,
    now: RefCell<State>,
    before: RefCell<Vec<State>>,
    path: RefCell<Path>,
    text: Cell<Matrix>,
    /// A picture in the program's own memory, that gets what was painted.
    given: Cell<(usize, usize, u32)>,
    /// What is under the layers that are being painted.
    under: RefCell<Vec<Rc<RefCell<Canvas>>>>,
}
impl Default for Context {
    fn default() -> Self {
        let (black, line) = (Colour::new(0., 0., 0., 1.), Stroke::default());
        Self {
            canvas: RefCell::default(),
            now: RefCell::new(State { by: Matrix::SAME, clip: Clip::default(), fill: black, stroke: black, line, dash: (0., Vec::new()), alpha: 1., font: None, mode: 0, shade: None }),
            before: RefCell::default(),
            path: RefCell::default(),
            text: Cell::new(Matrix::SAME),
            given: Cell::default(),
            under: RefCell::default(),
        }
    }
}
keeps!(Context);

/// A context whose picture is painted elsewhere, and how large it is.
#[derive(Default)]
struct Layer(found::Held, Cell<Size>);
keeps!(Layer);

pub const CLASSES: &[Own] = &[
    Own { name: "CGLayer", parent: "NSObject", keeps: keeping::<Layer>(), does: &[], class_does: &[] },
    Own { name: "__NSCFColor", parent: "NSObject", keeps: keeping::<Ink>(), does: does! { "isEqual:" same_ink; }, class_does: &[] },
    Own { name: "CGPath", parent: "NSObject", keeps: keeping::<Shape>(), does: &[], class_does: &[] },
    Own { name: "CGGradient", parent: "NSObject", keeps: keeping::<Run>(), does: &[], class_does: &[] },
    Own { name: "CGColorSpace", parent: "NSObject", keeps: keeping::<Space>(), does: &[], class_does: &[] },
    Own { name: "CGImage", parent: "NSObject", keeps: keeping::<Image>(), does: &[], class_does: &[] },
    Own { name: "CGDataProvider", parent: "NSObject", keeps: keeping::<Bytes>(), does: &[], class_does: &[] },
    Own { name: "CGContext", parent: "NSObject", keeps: keeping::<Context>(), does: &[], class_does: &[] },
];

/// The context drawing goes to now, and whether places go down in it. AppKit
/// alone draws this way, in the first thread.
static NOW: Shared<Vec<(usize, bool)>> = Shared::new(Vec::new());
pub fn current() -> Option<(&'static Context, bool)> {
    let (object, flipped) = *NOW.take().last()?;
    context(object as Id).map(|it| (it, flipped))
}
pub fn current_id() -> (Id, bool) {
    NOW.take().last().map_or((null_mut(), false), |one| (one.0 as Id, one.1))
}
/// Draw in this one until it is done.
pub fn push_current(object: Id, flipped: bool) {
    NOW.take().push((object as usize, flipped));
}
pub fn pop_current() {
    NOW.take().pop();
}
pub fn within<T>(object: Id, flipped: bool, what: impl FnOnce() -> T) -> T {
    push_current(object, flipped);
    let done = what();
    pop_current();
    done
}
pub fn set_current(object: Id, flipped: bool) {
    let mut all = NOW.take();
    all.pop();
    if !object.is_null() {
        all.push((object as usize, flipped));
    }
}

// Places and matrices.

extern "C" fn rect_make(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect::new(x, y, width, height)
}
extern "C" fn rect_inset(r: Rect, x: f64, y: f64) -> Rect {
    straight(r).within(x, y)
}
extern "C" fn rect_offset(r: Rect, x: f64, y: f64) -> Rect {
    r.moved(x, y)
}
/// With no size that is less than nothing.
fn straight(r: Rect) -> Rect {
    let (w, h) = (r.size.width, r.size.height);
    Rect::new(r.at.x + w.min(0.), r.at.y + h.min(0.), w.abs(), h.abs())
}
extern "C" fn rect_straight(r: Rect) -> Rect {
    straight(r)
}
const NOWHERE: Rect = Rect::new(f64::INFINITY, f64::INFINITY, 0., 0.);
extern "C" fn rect_common(a: Rect, b: Rect) -> Rect {
    let common = straight(a).common(&straight(b));
    if common.is_empty() { NOWHERE } else { common }
}
extern "C" fn ns_common(a: Rect, b: Rect) -> Rect {
    a.common(&b)
}
extern "C" fn rect_both(a: Rect, b: Rect) -> Rect {
    if rect_is_nowhere(a) { b } else if rect_is_nowhere(b) { a } else { a.both(&b) }
}
extern "C" fn rects_meet(a: Rect, b: Rect) -> bool {
    !straight(a).common(&straight(b)).is_empty()
}
extern "C" fn rect_has(r: Rect, p: Point) -> bool {
    straight(r).has(p)
}
extern "C" fn rect_has_rect(a: Rect, b: Rect) -> bool {
    a.at.x <= b.at.x && a.at.y <= b.at.y && a.right() >= b.right() && a.top() >= b.top()
}
extern "C" fn ns_has(p: Point, r: Rect, _: bool) -> bool {
    r.has(p)
}
extern "C" fn rect_same(a: Rect, b: Rect) -> bool {
    a == b
}
extern "C" fn rect_is_empty(r: Rect) -> bool {
    r.size.width == 0. || r.size.height == 0. || rect_is_nowhere(r)
}
extern "C" fn ns_is_empty(r: Rect) -> bool {
    r.is_empty()
}
extern "C" fn rect_is_nowhere(r: Rect) -> bool {
    r.at.x == f64::INFINITY || r.at.y == f64::INFINITY
}
extern "C" fn rect_whole(r: Rect) -> Rect {
    if rect_is_nowhere(r) {
        return r;
    }
    let r = straight(r);
    let (x, y) = (libm::floor(r.at.x), libm::floor(r.at.y));
    Rect::new(x, y, libm::ceil(r.right()) - x, libm::ceil(r.top()) - y)
}
extern "C" fn left(r: Rect) -> f64 {
    straight(r).at.x
}
extern "C" fn middle_x(r: Rect) -> f64 {
    r.at.x + r.size.width / 2.
}
extern "C" fn right(r: Rect) -> f64 {
    straight(r).right()
}
extern "C" fn low(r: Rect) -> f64 {
    straight(r).at.y
}
extern "C" fn middle_y(r: Rect) -> f64 {
    r.at.y + r.size.height / 2.
}
extern "C" fn top(r: Rect) -> f64 {
    straight(r).top()
}
extern "C" fn wide(r: Rect) -> f64 {
    r.size.width.abs()
}
extern "C" fn high(r: Rect) -> f64 {
    r.size.height.abs()
}
/// Cut a piece off, from the side that is named: 0 left, 1 low, 2 right, 3 top.
extern "C" fn divide(r: Rect, slice: *mut Rect, rest: *mut Rect, by: f64, side: u32) {
    let by = by.clamp(0., if side % 2 == 0 { r.size.width } else { r.size.height });
    let (x, y, w, h) = (r.at.x, r.at.y, r.size.width, r.size.height);
    let (one, two) = match side {
        0 => (Rect::new(x, y, by, h), Rect::new(x + by, y, w - by, h)),
        1 => (Rect::new(x, y, w, by), Rect::new(x, y + by, w, h - by)),
        2 => (Rect::new(x + w - by, y, by, h), Rect::new(x, y, w - by, h)),
        _ => (Rect::new(x, y + h - by, w, by), Rect::new(x, y, w, h - by)),
    };
    maybe(slice, one);
    maybe(rest, two);
}
extern "C" fn point_same(a: Point, b: Point) -> bool {
    a == b
}
extern "C" fn size_same(a: Size, b: Size) -> bool {
    a == b
}

extern "C" fn matrix_make(a: f64, b: f64, c: f64, d: f64, tx: f64, ty: f64) -> Matrix {
    Matrix { a, b, c, d, tx, ty }
}
extern "C" fn matrix_moves(tx: f64, ty: f64) -> Matrix {
    Matrix::move_by(tx, ty)
}
extern "C" fn matrix_scales(x: f64, y: f64) -> Matrix {
    Matrix::scale(x, y)
}
extern "C" fn matrix_turns(by: f64) -> Matrix {
    Matrix::turn(by)
}
extern "C" fn matrix_move(m: Matrix, tx: f64, ty: f64) -> Matrix {
    Matrix::move_by(tx, ty).then(&m)
}
extern "C" fn matrix_scale(m: Matrix, x: f64, y: f64) -> Matrix {
    Matrix::scale(x, y).then(&m)
}
extern "C" fn matrix_turn(m: Matrix, by: f64) -> Matrix {
    Matrix::turn(by).then(&m)
}
extern "C" fn matrix_both(a: Matrix, b: Matrix) -> Matrix {
    a.then(&b)
}
extern "C" fn matrix_back(m: Matrix) -> Matrix {
    m.back().unwrap_or(m)
}
extern "C" fn matrix_same(a: Matrix, b: Matrix) -> bool {
    a == b
}
extern "C" fn matrix_is_same(m: Matrix) -> bool {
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

// Paths.

fn matrix(at: *const Matrix) -> Matrix {
    if at.is_null() { Matrix::SAME } else { get(at) }
}
pub fn path_id(path: Path) -> Id {
    let new = objc::create(objc::class("CGPath"), 0);
    *kept::<Shape>(new).0.borrow_mut() = path;
    new
}
pub fn path_of(object: Id) -> Path {
    if object.is_null() { Path::default() } else { kept::<Shape>(object).0.borrow().clone() }
}
/// Add to a path what is written for one that nothing moves.
fn add_to(path: Id, by: *const Matrix, what: impl FnOnce(&mut Path)) {
    if path.is_null() {
        return;
    }
    let mut own = kept::<Shape>(path).0.borrow_mut();
    if by.is_null() {
        return what(&mut own);
    }
    // Curves go on from where the last ended, seen from before it is moved.
    let by = get(by);
    let mut new = Path::default();
    let here = by.back().zip(own.here()).map(|(back, here)| back.of(here));
    if let Some(here) = here {
        new.go(here.x, here.y);
    }
    what(&mut new);
    own.0.extend(new.moved(&by).0.into_iter().skip(usize::from(here.is_some())));
}
extern "C" fn path_new() -> Id {
    path_id(Path::default())
}
extern "C" fn path_rect(r: Rect, by: *const Matrix) -> Id {
    let new = path_new();
    path_add_rect(new, by, r);
    new
}
extern "C" fn path_oval(r: Rect, by: *const Matrix) -> Id {
    let new = path_new();
    path_add_oval(new, by, r);
    new
}
extern "C" fn path_round(r: Rect, width: f64, height: f64, by: *const Matrix) -> Id {
    let new = path_new();
    path_add_round(new, by, r, width, height);
    new
}
extern "C" fn path_copy(path: Id) -> Id {
    if path.is_null() { path } else { path_id(path_of(path)) }
}
extern "C" fn path_copy_by(path: Id, by: *const Matrix) -> Id {
    path_id(path_of(path).moved(&matrix(by)))
}
extern "C" fn path_go(path: Id, by: *const Matrix, x: f64, y: f64) {
    add_to(path, by, |path| path.go(x, y));
}
extern "C" fn path_line(path: Id, by: *const Matrix, x: f64, y: f64) {
    add_to(path, by, |path| path.line(x, y));
}
#[allow(clippy::too_many_arguments)] // Apple's function has as many.
extern "C" fn path_curve(path: Id, by: *const Matrix, ax: f64, ay: f64, bx: f64, by_: f64, x: f64, y: f64) {
    add_to(path, by, |path| path.curve(Point { x: ax, y: ay }, Point { x: bx, y: by_ }, Point { x, y }));
}
extern "C" fn path_bow(path: Id, by: *const Matrix, ax: f64, ay: f64, x: f64, y: f64) {
    add_to(path, by, |path| path.bow(Point { x: ax, y: ay }, Point { x, y }));
}
extern "C" fn path_close(path: Id) {
    kept::<Shape>(path).0.borrow_mut().close();
}
extern "C" fn path_add_rect(path: Id, by: *const Matrix, r: Rect) {
    add_to(path, by, |path| path.rect(r));
}
extern "C" fn path_add_oval(path: Id, by: *const Matrix, r: Rect) {
    add_to(path, by, |path| path.oval(r));
}
extern "C" fn path_add_round(path: Id, by: *const Matrix, r: Rect, width: f64, _: f64) {
    add_to(path, by, |path| path.round(r, width));
}
extern "C" fn path_add_lines(path: Id, by: *const Matrix, all: *const Point, count: usize) {
    add_to(path, by, |path| lines(path, all, count));
}
fn lines(path: &mut Path, all: *const Point, count: usize) {
    for n in 0..count {
        let p = get(all.wrapping_add(n));
        if n == 0 { path.go(p.x, p.y) } else { path.line(p.x, p.y) }
    }
}
#[allow(clippy::too_many_arguments)]
extern "C" fn path_arc(path: Id, by: *const Matrix, x: f64, y: f64, radius: f64, from: f64, to: f64, clockwise: bool) {
    add_to(path, by, |path| path.arc(Point { x, y }, radius, from, to, clockwise));
}
extern "C" fn path_arc_to(path: Id, by: *const Matrix, ax: f64, ay: f64, x: f64, y: f64, radius: f64) {
    // The circle is one before the matrix, so where the path is comes back through it.
    let Some(back) = matrix(by).back() else { return };
    if !path.is_null() {
        let mut path = kept::<Shape>(path).0.borrow_mut();
        let from = path.here();
        let mut corner = Path::default();
        if let Some(from) = from {
            let from = back.of(from);
            corner.go(from.x, from.y);
        }
        corner.arc_to(Point { x: ax, y: ay }, Point { x, y }, radius);
        let steps = corner.moved(&matrix(by)).0;
        path.0.extend(steps.into_iter().skip(usize::from(from.is_some())));
    }
}
extern "C" fn path_arc_by(path: Id, by: *const Matrix, x: f64, y: f64, radius: f64, from: f64, turn: f64) {
    add_to(path, by, |path| path.arc(Point { x, y }, radius, from, from + turn, turn < 0.));
}
extern "C" fn path_add_rects(path: Id, by: *const Matrix, all: *const Rect, count: usize) {
    add_to(path, by, |path| rects(path, all, count));
}
fn rects(path: &mut Path, all: *const Rect, count: usize) {
    (0..count).for_each(|n| path.rect(get(all.wrapping_add(n))));
}
extern "C" fn path_add(path: Id, by: *const Matrix, other: Id) {
    let other = path_of(other);
    if !path.is_null() {
        kept::<Shape>(path).0.borrow_mut().add(&other, &matrix(by));
    }
}
extern "C" fn path_is_empty(path: Id) -> bool {
    path_of(path).is_empty()
}
extern "C" fn path_here(path: Id) -> Point {
    path_of(path).here().unwrap_or_default()
}
extern "C" fn path_bounds(path: Id) -> Rect {
    path_of(path).bounds().unwrap_or(NOWHERE)
}
extern "C" fn path_same(a: Id, b: Id) -> bool {
    a == b || !a.is_null() && !b.is_null() && path_of(a) == path_of(b)
}
extern "C" fn path_has(path: Id, by: *const Matrix, at: Point, odd: bool) -> bool {
    has(&path_of(path).moved(&matrix(by)), at, odd)
}
/// Whether a place is inside.
pub fn has(path: &Path, at: Point, odd: bool) -> bool {
    // One pixel, so small that it is a place.
    const NEAR: f64 = 64.;
    let path = path.moved(&Matrix { a: NEAR, d: NEAR, tx: 0.5 - at.x * NEAR, ty: 0.5 - at.y * NEAR, ..Matrix::SAME });
    cover(&path, odd, Area::new(0, 0, 1, 1)).at(0, 0) > 127
}
extern "C" fn path_dashed(path: Id, by: *const Matrix, phase: f64, lengths: *const f64, count: usize) -> Id {
    let lengths: Vec<f64> = (0..count).map(|n| get(lengths.wrapping_add(n))).collect();
    path_id(path_of(path).dashed(phase, &lengths, 0.05).moved(&matrix(by)))
}
fn cap(n: i32) -> Cap {
    [Cap::Butt, Cap::Round, Cap::Square].get(n as usize).copied().unwrap_or_default()
}
fn join(n: i32) -> Join {
    [Join::Miter, Join::Round, Join::Bevel].get(n as usize).copied().unwrap_or_default()
}
extern "C" fn path_stroked(path: Id, by: *const Matrix, width: f64, caps: i32, joins: i32, miter: f64) -> Id {
    path_id(path_of(path).stroked(&Stroke { width, cap: cap(caps), join: join(joins), miter }, 0.05).moved(&matrix(by)))
}
/// Give each step to the program: what it is, and where its points are.
extern "C" fn path_each(path: Id, with: *mut u8, does: extern "C" fn(*mut u8, *const Told)) {
    for step in path_of(path).0 {
        let (kind, points) = match step {
            Step::Move(a) => (0, [a, a, a]),
            Step::Line(a) => (1, [a, a, a]),
            Step::Curve(a, b, c) => (3, [a, b, c]),
            Step::Close => (4, [Point::default(); 3]),
        };
        does(with, &Told { kind, points: points.as_ptr() });
    }
}
#[repr(C)]
struct Told {
    kind: i32,
    points: *const Point,
}

// Kept as tables, as property lists can have them.

fn said(all: &[(&str, f64)]) -> Id {
    let all: Vec<(Id, Id)> = all.iter().map(|&(name, value)| (found::text::make(name), found::number::real(value))).collect();
    objc::retain(found::table::make(&all))
}
extern "C" fn point_said(p: Point) -> Id {
    said(&[("X", p.x), ("Y", p.y)])
}
extern "C" fn size_said(size: Size) -> Id {
    said(&[("Width", size.width), ("Height", size.height)])
}
extern "C" fn rect_said(r: Rect) -> Id {
    said(&[("X", r.at.x), ("Y", r.at.y), ("Width", r.size.width), ("Height", r.size.height)])
}
fn read_said<const N: usize>(from: Id, names: [&str; N], to: *mut [f64; N]) -> bool {
    let all = names.map(|name| found::table::get_value(from, name));
    let is = all.iter().all(|&one| !one.is_null() && objc::is_kind(one, objc::class("NSNumber")));
    if is {
        put(to, all.map(|one| send!(one, "doubleValue"; f64)));
    }
    is
}
extern "C" fn point_read(from: Id, to: *mut [f64; 2]) -> bool {
    read_said(from, ["X", "Y"], to)
}
extern "C" fn size_read(from: Id, to: *mut [f64; 2]) -> bool {
    read_said(from, ["Width", "Height"], to)
}
extern "C" fn rect_read(from: Id, to: *mut [f64; 4]) -> bool {
    read_said(from, ["X", "Y", "Width", "Height"], to)
}

// Colours.

pub fn ink(colour: Colour) -> Id {
    let new = objc::create(objc::class("__NSCFColor"), 0);
    kept::<Ink>(new).0.set(colour);
    new
}
pub fn colour_of(object: Id) -> Colour {
    if object.is_null() { Colour::default() } else { kept::<Ink>(object).0.get() }
}
extern "C" fn same_ink(a: Id, _: objc::Sel, b: Id) -> bool {
    ink_same(a, b)
}
extern "C" fn ink_same(a: Id, b: Id) -> bool {
    a == b || !a.is_null() && !b.is_null() && objc::class_of(a) == objc::class_of(b) && colour_of(a) == colour_of(b)
}
fn space(parts: usize) -> Id {
    let new = objc::create(objc::class("CGColorSpace"), 0);
    kept::<Space>(new).0.set(parts);
    new
}
extern "C" fn space_rgb() -> Id {
    space(3)
}
extern "C" fn space_grey() -> Id {
    space(1)
}
extern "C" fn space_cmyk() -> Id {
    space(4)
}
extern "C" fn space_named(name: Id) -> Id {
    let name = shown(name);
    space(if name.contains("Gray") { 1 } else if name.contains("CMYK") { 4 } else { 3 })
}
/// Whether it is of greys, of red, green and blue, or of inks.
extern "C" fn space_model(object: Id) -> i32 {
    [0, 0, 1, 1, 2][parts_of(object).min(4)]
}
/// None here goes by a table.
extern "C" fn space_table_count(_: Id) -> usize {
    0
}
extern "C" fn space_table(_: Id, _: *mut u8) {}
extern "C" fn space_parts(object: Id) -> usize {
    parts_of(object)
}
fn parts_of(space: Id) -> usize {
    if space.is_null() { 3 } else { kept::<Space>(space).0.get().max(1) }
}
/// A colour out of the parts a space has, with alpha behind them.
fn read_colour(parts: usize, at: *const f64, alpha: Option<f64>) -> Colour {
    let one = |n: usize| get(at.wrapping_add(n));
    let alpha = alpha.unwrap_or_else(|| one(parts));
    match parts {
        1 => Colour::new(one(0), one(0), one(0), alpha),
        4 => cmyk(one(0), one(1), one(2), one(3), alpha),
        _ => Colour::new(one(0), one(1), one(2), alpha),
    }
}
fn cmyk(c: f64, m: f64, y: f64, k: f64, alpha: f64) -> Colour {
    let left = |n: f64| (1. - n.clamp(0., 1.)) * (1. - k.clamp(0., 1.));
    Colour::new(left(c), left(m), left(y), alpha)
}
extern "C" fn ink_new(space: Id, parts: *const f64) -> Id {
    ink(read_colour(parts_of(space), parts, None))
}
extern "C" fn ink_rgb(r: f64, g: f64, b: f64, a: f64) -> Id {
    ink(Colour::new(r, g, b, a))
}
extern "C" fn ink_grey(white: f64, a: f64) -> Id {
    ink(Colour::new(white, white, white, a))
}
extern "C" fn ink_alpha(object: Id, alpha: f64) -> Id {
    ink(Colour { alpha, ..colour_of(object) })
}
extern "C" fn ink_named(name: Id) -> Id {
    let name = shown(name);
    let white = if name.ends_with("White") { 1. } else { 0. };
    let new = ink_grey(white, if name.ends_with("Clear") { 0. } else { 1. });
    objc::autorelease(new)
}
extern "C" fn ink_get_alpha(object: Id) -> f64 {
    colour_of(object).alpha
}
extern "C" fn ink_parts(object: Id) -> *const f64 {
    // They are there as long as the colour is.
    kept::<Ink>(object).0.as_ptr().cast()
}
extern "C" fn ink_count(_: Id) -> usize {
    4
}
extern "C" fn ink_space(_: Id) -> Id {
    objc::autorelease(space(3))
}
pub fn colours_id(all: Vec<(f64, Colour)>) -> Id {
    let new = objc::create(objc::class("CGGradient"), 0);
    *kept::<Run>(new).0.borrow_mut() = Colours(all);
    new
}
/// Where colours are if nobody said it: one as far from the next as all.
fn place(places: *const f64, n: usize, count: usize) -> f64 {
    if places.is_null() { n as f64 / (count.max(2) - 1) as f64 } else { get(places.wrapping_add(n)) }
}
extern "C" fn run_of_parts(space: Id, parts: *const f64, places: *const f64, count: usize) -> Id {
    let of = parts_of(space);
    sorted((0..count).map(|n| (place(places, n, count), read_colour(of, parts.wrapping_add(n * (of + 1)), None))).collect())
}
extern "C" fn run_of_colours(_: Id, all: Id, places: *const f64) -> Id {
    let all = list::items(all);
    sorted(all.iter().enumerate().map(|(n, &one)| (place(places, n, all.len()), colour_of(one))).collect())
}
fn sorted(mut all: Vec<(f64, Colour)>) -> Id {
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    colours_id(all)
}

// Pictures.

pub fn image(canvas: Rc<Canvas>) -> Id {
    let new = objc::create(objc::class("CGImage"), 0);
    *kept::<Image>(new).0.borrow_mut() = Some(canvas);
    new
}
pub fn canvas_of(object: Id) -> Option<Rc<Canvas>> {
    if object.is_null() { None } else { kept::<Image>(object).0.borrow().clone() }
}
extern "C" fn image_width(object: Id) -> usize {
    canvas_of(object).map_or(0, |canvas| canvas.width)
}
extern "C" fn image_height(object: Id) -> usize {
    canvas_of(object).map_or(0, |canvas| canvas.height)
}
extern "C" fn image_cut(object: Id, r: Rect) -> Id {
    let Some(from) = canvas_of(object) else { return null_mut() };
    let r = straight(r).common(&Rect::new(0., 0., from.width as f64, from.height as f64));
    let (x, y, w, h) = (r.at.x as usize, r.at.y as usize, r.size.width as usize, r.size.height as usize);
    let Some(mut new) = Canvas::new(w, h).filter(|new| !new.pixels.is_empty()) else { return null_mut() };
    for (row, out) in new.pixels.chunks_exact_mut(w).enumerate() {
        out.copy_from_slice(&from.pixels[(y + row) * from.width + x..][..w]);
    }
    image(Rc::new(new))
}
/// A copy in which nothing is where each part of a colour is between the two it is given.
extern "C" fn image_without(object: Id, limits: *const f64) -> Id {
    let Some(from) = canvas_of(object) else { return null_mut() };
    let limits: [f64; 6] = core::array::from_fn(|n| get(limits.wrapping_add(n)));
    let mut new = (*from).clone();
    for pixel in &mut new.pixels {
        let [_, rgb @ ..] = pixel.to_be_bytes();
        if rgb.iter().zip(limits.chunks_exact(2)).all(|(&part, limit)| (limit[0]..=limit[1]).contains(&f64::from(part))) {
            *pixel = 0;
        }
    }
    image(Rc::new(new))
}
fn provider(bytes: Vec<u8>) -> Id {
    let new = objc::create(objc::class("CGDataProvider"), 0);
    *kept::<Bytes>(new).0.borrow_mut() = bytes;
    new
}
extern "C" fn provider_of_data(data: Id) -> Id {
    provider(list::bytes_of(data))
}
extern "C" fn provider_of_bytes(with: *mut u8, at: *const u8, count: usize, end: Option<extern "C" fn(*mut u8, *const u8, usize)>) -> Id {
    let new = provider(crate::raw::bytes(at, count).to_vec());
    if let Some(end) = end {
        end(with, at, count);
    }
    new
}
/// What a picture's bits mean: where alpha is, whether the others are already
/// less by it, and whether the four bytes are in the other order.
fn pixel(bytes: [u8; 4], info: u32) -> u32 {
    let bytes = if info & 0x7000 == 0x2000 { [bytes[3], bytes[2], bytes[1], bytes[0]] } else { bytes };
    let (alpha, rgb) = match info & 31 {
        0 | 5 => (255, [bytes[0], bytes[1], bytes[2]]),
        6 => (255, [bytes[1], bytes[2], bytes[3]]),
        2 | 4 => (bytes[0], [bytes[1], bytes[2], bytes[3]]),
        _ => (bytes[3], [bytes[0], bytes[1], bytes[2]]),
    };
    let less = matches!(info & 31, 3 | 4);
    let one = |n: u8| if less { (u32::from(n) * u32::from(alpha) + 127) / 255 } else { u32::from(n).min(alpha.into()) };
    u32::from(alpha) << 24 | one(rgb[0]) << 16 | one(rgb[1]) << 8 | one(rgb[2])
}
/// Pictures of 8 bits to a part, of one, three or four parts.
pub fn read_pixels(bytes: &[u8], (width, height): (usize, usize), bits: usize, row: usize, info: u32) -> Option<Canvas> {
    let mut canvas = Canvas::new(width, height)?;
    for (y, out) in canvas.pixels.chunks_exact_mut(width.max(1)).enumerate() {
        let from = bytes.get(y.checked_mul(row)?..)?;
        for (x, out) in out.iter_mut().enumerate() {
            let one = from.get(x * bits / 8..)?;
            *out = match bits {
                8 => {
                    let grey = u32::from(*one.first()?);
                    0xff00_0000 | grey << 16 | grey << 8 | grey
                }
                24 => pixel([*one.first()?, *one.get(1)?, *one.get(2)?, 255], 5),
                32 => pixel(*one.first_chunk()?, info),
                _ => return None,
            };
        }
    }
    Some(canvas)
}
#[allow(clippy::too_many_arguments)]
extern "C" fn image_new(width: usize, height: usize, _: usize, bits: usize, row: usize, _: Id, info: u32, from: Id, _: *const f64, _: bool, _: i32) -> Id {
    if from.is_null() {
        return null_mut();
    }
    let bytes = kept::<Bytes>(from).0.borrow();
    read_pixels(&bytes, (width, height), bits, row, info).map_or(null_mut(), |canvas| image(Rc::new(canvas)))
}

// Contexts.

pub fn context(object: Id) -> Option<&'static Context> {
    (!object.is_null()).then(|| kept::<Context>(object))
}
/// One that paints in a picture, with its lower left corner as 0.
pub fn context_for(canvas: Rc<RefCell<Canvas>>) -> Id {
    let new = objc::create(objc::class("CGContext"), 0);
    let it = kept::<Context>(new);
    let (area, height) = (canvas.borrow().area(), canvas.borrow().height as f64);
    let mut now = it.now.borrow_mut();
    now.clip = Clip::new(area);
    now.by = Matrix { d: -1., ty: height, ..Matrix::SAME };
    drop(now);
    *it.canvas.borrow_mut() = canvas;
    new
}
#[allow(clippy::too_many_arguments)]
extern "C" fn context_new(at: *mut u8, width: usize, height: usize, bits: usize, row: usize, _: Id, info: u32) -> Id {
    let Some(mut canvas) = Canvas::new(width, height).filter(|_| bits == 8 && matches!(info & 31, 1 | 2 | 5 | 6)) else { return null_mut() };
    if !at.is_null() && row >= width * 4 {
        for (n, out) in canvas.pixels.iter_mut().enumerate() {
            *out = pixel(get(at.wrapping_add(n / width * row + n % width * 4).cast()), info);
        }
    }
    let new = context_for(Rc::new(RefCell::new(canvas)));
    kept::<Context>(new).given.set((at as usize, row, info));
    new
}
impl Context {
    /// Put what was painted where the program wants to have it.
    fn give(&self) {
        let (at, row, info) = self.given.get();
        if at == 0 {
            return;
        }
        let canvas = self.canvas.borrow();
        let canvas = canvas.borrow();
        for (n, &pixel) in canvas.pixels.iter().enumerate() {
            let [a, r, g, b] = pixel.to_be_bytes();
            let bytes = if matches!(info & 31, 2 | 6) { [a, r, g, b] } else { [r, g, b, a] };
            let bytes = if info & 0x7000 == 0x2000 { [bytes[3], bytes[2], bytes[1], bytes[0]] } else { bytes };
            put((at + n / canvas.width * row + n % canvas.width * 4) as *mut [u8; 4], bytes);
        }
    }
    pub fn save(&self) {
        let now = self.now.borrow().clone();
        self.before.borrow_mut().push(now);
    }
    pub fn restore(&self) {
        if let Some(before) = self.before.borrow_mut().pop() {
            *self.now.borrow_mut() = before;
        }
    }
    /// How many states there are to go back to.
    pub fn depth(&self) -> usize {
        self.before.borrow().len()
    }
    pub fn matrix(&self) -> Matrix {
        self.now.borrow().by
    }
    /// Everything from now on is moved by this first.
    pub fn go_by(&self, by: &Matrix) {
        let mut now = self.now.borrow_mut();
        now.by = by.then(&now.by);
    }
    pub fn set_fill(&self, colour: Colour) {
        self.now.borrow_mut().fill = colour;
    }
    pub fn set_stroke(&self, colour: Colour) {
        self.now.borrow_mut().stroke = colour;
    }
    pub fn set_line(&self, line: Stroke, dash: (f64, Vec<f64>)) {
        let mut now = self.now.borrow_mut();
        now.line = line;
        now.dash = dash;
    }
    pub fn clip_to(&self, path: &Path, odd: bool) {
        let mut now = self.now.borrow_mut();
        let mask = cover(&path.moved(&now.by), odd, now.clip.area);
        now.clip = now.clip.and(mask);
    }
    pub fn clip_bounds(&self) -> Rect {
        let now = self.now.borrow();
        let a = now.clip.area;
        now.by.back().map_or(Rect::default(), |back| back.of_rect(Rect::new(a.left.into(), a.top.into(), a.width() as f64, a.height() as f64)))
    }
    fn paint(&self, path: &Path, odd: bool, paint: &Paint) {
        let now = self.now.borrow();
        let mask = cover(path, odd, self.reach(&now));
        self.put(&now, &mask, paint, now.alpha);
    }
    /// Where something can be painted that is seen, or whose shade is.
    fn reach(&self, now: &State) -> Area {
        if now.shade.is_some() { self.canvas.borrow().borrow().area() } else { now.clip.area }
    }
    /// All that is painted comes here.
    fn put(&self, now: &State, mask: &Mask, paint: &Paint, alpha: f64) {
        let (canvas, alpha) = (self.canvas.borrow(), (alpha * 255. + 0.5) as u32);
        let mut canvas = canvas.borrow_mut();
        if let Some((by, far, colour)) = now.shade
            && let Some(mut alone) = Canvas::new(canvas.width, canvas.height)
        {
            alone.fill(mask, &Clip::new(alone.area()), paint, alpha);
            if let Some((area, shade)) = alone.shade(mask.area, colour, far) {
                // Up is up, whatever moves the rest.
                let (x, y) = (libm::round(by.width) as i32, libm::round(-by.height) as i32);
                let area = Area::new(area.left + x, area.top + y, area.right + x, area.bottom + y);
                let back = Matrix::move_by((-area.left).into(), (-area.top).into());
                canvas.fill(&Mask::all(area.common(&now.clip.area)), &now.clip, &Paint::Picture { from: &shade, back }, 255);
            }
        }
        canvas.fill(mask, &now.clip, paint, alpha);
    }
    /// What is painted from here on is put on the rest as one.
    fn begin_layer(&self) {
        self.save();
        let (width, height) = {
            let canvas = self.canvas.borrow();
            let canvas = canvas.borrow();
            (canvas.width, canvas.height)
        };
        let new = Canvas::new(width, height).map_or_else(|| self.canvas.borrow().clone(), |new| Rc::new(RefCell::new(new)));
        self.under.borrow_mut().push(self.canvas.replace(new));
        let mut now = self.now.borrow_mut();
        (now.alpha, now.shade) = (1., None);
    }
    fn end_layer(&self) {
        let Some(under) = self.under.borrow_mut().pop() else { return };
        let layer = self.canvas.replace(under.clone());
        self.restore();
        // Without room for one it was painted on the rest itself.
        if !Rc::ptr_eq(&layer, &under) {
            let now = self.now.borrow();
            let layer = layer.borrow();
            self.put(&now, &Mask::all(self.reach(&now)), &Paint::Picture { from: &layer, back: Matrix::SAME }, now.alpha);
        }
    }
    pub fn set_shade(&self, by: Size, far: f64, colour: Option<Colour>) {
        self.now.borrow_mut().shade = colour.map(|colour| (by, far, colour));
    }
    pub fn fill(&self, path: &Path, odd: bool) {
        let (path, colour) = {
            let now = self.now.borrow();
            (path.moved(&now.by), now.fill)
        };
        self.paint(&path, odd, &Paint::Plain(colour.pixel()));
    }
    pub fn stroke(&self, path: &Path) {
        let outline = self.outline(path);
        let colour = self.now.borrow().stroke;
        self.paint(&outline, false, &Paint::Plain(colour.pixel()));
    }
    /// What a stroke along a path covers, in pixels.
    fn outline(&self, path: &Path) -> Path {
        let now = self.now.borrow();
        let fine = 0.05 / now.by.by().max(1e-6);
        let dashed = if now.dash.1.is_empty() { None } else { Some(path.dashed(now.dash.0, &now.dash.1, fine)) };
        dashed.as_ref().unwrap_or(path).stroked(&now.line, fine).moved(&now.by)
    }
    /// Colours along a way, all over where it may be painted.
    pub fn colours(&self, colours: &Colours, way: Way, on: (bool, bool)) {
        let now = self.now.borrow();
        let Some(back) = now.by.back() else { return };
        self.put(&now, &Mask::all(now.clip.area), &Paint::Colours { colours, way, on, back }, now.alpha);
    }
    /// A picture as large as `to`; its first row is the upper one, or the lower
    /// if that is how the program's rows go.
    pub fn picture(&self, from: &Canvas, to: Rect, turned: bool, alpha: f64) {
        if from.pixels.is_empty() || to.is_empty() {
            return;
        }
        let now = self.now.borrow();
        let (w, h) = (to.size.width / from.width as f64, to.size.height / from.height as f64);
        let own = if turned { Matrix { a: w, d: h, tx: to.at.x, ty: to.at.y, ..Matrix::SAME } } else { Matrix { a: w, d: -h, tx: to.at.x, ty: to.top(), ..Matrix::SAME } };
        let Some(back) = own.then(&now.by).back() else { return };
        let mut path = Path::default();
        path.rect(to);
        let mask = cover(&path.moved(&now.by), false, self.reach(&now));
        self.put(&now, &mask, &Paint::Picture { from, back }, now.alpha * alpha);
    }
    /// The same picture again and again, from `first` on all ways, over all that may be painted.
    fn tiles(&self, from: &Canvas, first: Rect) {
        let all = self.clip_bounds();
        let count = |from: f64, to: f64, first: f64, long: f64| (libm::floor((from - first) / long), libm::ceil((to - first) / long));
        let (left, right) = count(all.at.x, all.right(), first.at.x, first.size.width);
        let (low, top) = count(all.at.y, all.top(), first.at.y, first.size.height);
        // None of them is smaller than a part of a pixel that can be seen.
        if !((right - left) * (top - low) <= 1e6) {
            return;
        }
        for y in low as i64..top as i64 {
            for x in left as i64..right as i64 {
                let at = Point { x: first.at.x + x as f64 * first.size.width, y: first.at.y + y as f64 * first.size.height };
                self.picture(from, Rect { at, size: first.size }, false, 1.);
            }
        }
    }
    /// What was painted until now.
    pub fn seen(&self) -> Canvas {
        self.canvas.borrow().borrow().clone()
    }
    fn take_path(&self) -> Path {
        self.path.take()
    }
}

impl Layer {
    fn picture(&self) -> Canvas {
        kept::<Context>(self.0.get()).seen()
    }
}
extern "C" fn layer_new(_: Id, size: Size, _: Id) -> Id {
    let (width, height) = (libm::ceil(size.width), libm::ceil(size.height));
    if !(width >= 1. && height >= 1.) {
        return null_mut();
    }
    let Some(canvas) = Canvas::new(width as usize, height as usize) else { return null_mut() };
    let new = objc::create(objc::class("CGLayer"), 0);
    let it = kept::<Layer>(new);
    it.0.set(objc::autorelease(context_for(Rc::new(RefCell::new(canvas)))));
    it.1.set(Size { width, height });
    new
}
extern "C" fn layer_size(object: Id) -> Size {
    kept::<Layer>(object).1.get()
}
extern "C" fn layer_context(object: Id) -> Id {
    kept::<Layer>(object).0.get()
}

macro_rules! contexts {
    ($($name:ident($it:ident $(, $word:ident: $kind:ty)*) $what:block)*) => {$(
        extern "C" fn $name(object: Id $(, $word: $kind)*) {
            let Some($it) = context(object) else { return };
            $what
        }
    )*};
}
contexts! {
    save(it) { it.save(); }
    restore(it) { it.restore(); }
    move_by(it, x: f64, y: f64) { it.go_by(&Matrix::move_by(x, y)); }
    scale_by(it, x: f64, y: f64) { it.go_by(&Matrix::scale(x, y)); }
    turn_by(it, by: f64) { it.go_by(&Matrix::turn(by)); }
    concat(it, by: Matrix) { it.go_by(&by); }
    begin_path(it) { it.take_path(); }
    go(it, x: f64, y: f64) { it.path.borrow_mut().go(x, y); }
    line(it, x: f64, y: f64) { it.path.borrow_mut().line(x, y); }
    close(it) { it.path.borrow_mut().close(); }
    add_rect(it, r: Rect) { it.path.borrow_mut().rect(r); }
    add_oval(it, r: Rect) { it.path.borrow_mut().oval(r); }
    add_lines(it, all: *const Point, count: usize) { lines(&mut it.path.borrow_mut(), all, count); }
    add_path(it, path: Id) { it.path.borrow_mut().add(&path_of(path), &Matrix::SAME); }
    curve(it, ax: f64, ay: f64, bx: f64, by: f64, x: f64, y: f64) { it.path.borrow_mut().curve(Point { x: ax, y: ay }, Point { x: bx, y: by }, Point { x, y }); }
    bow(it, ax: f64, ay: f64, x: f64, y: f64) { it.path.borrow_mut().bow(Point { x: ax, y: ay }, Point { x, y }); }
    arc_to(it, ax: f64, ay: f64, x: f64, y: f64, radius: f64) { it.path.borrow_mut().arc_to(Point { x: ax, y: ay }, Point { x, y }, radius); }
    add_rects(it, all: *const Rect, count: usize) { rects(&mut it.path.borrow_mut(), all, count); }
    clip_rects(it, all: *const Rect, count: usize) { let mut path = Path::default(); rects(&mut path, all, count); it.clip_to(&path, false); }
    fill_rects(it, all: *const Rect, count: usize) { let mut path = Path::default(); rects(&mut path, all, count); it.fill(&path, false); }
    arc(it, x: f64, y: f64, radius: f64, from: f64, to: f64, clockwise: i32) { it.path.borrow_mut().arc(Point { x, y }, radius, from, to, clockwise != 0); }
    fill(it) { let path = it.take_path(); it.fill(&path, false); }
    fill_odd(it) { let path = it.take_path(); it.fill(&path, true); }
    stroke(it) { let path = it.take_path(); it.stroke(&path); }
    // Fill, by how often or by an odd number; stroke; both ways of both.
    draw_path(it, mode: i32) {
        let path = it.take_path();
        if matches!(mode, 0 | 1 | 3 | 4) { it.fill(&path, matches!(mode, 1 | 4)); }
        if mode >= 2 { it.stroke(&path); }
    }
    clip(it) { let path = it.take_path(); it.clip_to(&path, false); }
    clip_odd(it) { let path = it.take_path(); it.clip_to(&path, true); }
    clip_rect(it, r: Rect) { let mut path = Path::default(); path.rect(r); it.clip_to(&path, false); }
    fill_rect(it, r: Rect) { let mut path = Path::default(); path.rect(r); it.fill(&path, false); }
    fill_oval(it, r: Rect) { let mut path = Path::default(); path.oval(r); it.fill(&path, false); }
    stroke_rect(it, r: Rect) { let mut path = Path::default(); path.rect(r); it.stroke(&path); }
    stroke_rect_wide(it, r: Rect, width: f64) { it.save(); it.now.borrow_mut().line.width = width; let mut path = Path::default(); path.rect(r); it.stroke(&path); it.restore(); }
    stroke_oval(it, r: Rect) { let mut path = Path::default(); path.oval(r); it.stroke(&path); }
    stroke_pairs(it, all: *const Point, count: usize) {
        let mut path = Path::default();
        for n in 0..count / 2 { lines(&mut path, all.wrapping_add(2 * n), 2); }
        it.stroke(&path);
    }
    clear_rect(it, r: Rect) {
        let r = it.matrix().of_rect(r);
        let area = Area::new(libm::round(r.at.x) as i32, libm::round(r.at.y) as i32, libm::round(r.right()) as i32, libm::round(r.top()) as i32);
        let area = area.common(&it.now.borrow().clip.area);
        it.canvas.borrow().borrow_mut().set(area, 0);
    }
    stroked_path(it) {
        let path = it.take_path();
        let outline = it.outline(&path);
        if let Some(back) = it.matrix().back() { *it.path.borrow_mut() = outline.moved(&back); }
    }
    set_width(it, width: f64) { it.now.borrow_mut().line.width = width; }
    set_cap(it, how: i32) { it.now.borrow_mut().line.cap = cap(how); }
    set_join(it, how: i32) { it.now.borrow_mut().line.join = join(how); }
    set_miter(it, most: f64) { it.now.borrow_mut().line.miter = most; }
    set_dash(it, phase: f64, lengths: *const f64, count: usize) {
        it.now.borrow_mut().dash = (phase, if lengths.is_null() { Vec::new() } else { (0..count).map(|n| get(lengths.wrapping_add(n))).collect() });
    }
    set_alpha(it, alpha: f64) { it.now.borrow_mut().alpha = alpha.clamp(0., 1.); }
    fill_rgb(it, r: f64, g: f64, b: f64, a: f64) { it.set_fill(Colour::new(r, g, b, a)); }
    stroke_rgb(it, r: f64, g: f64, b: f64, a: f64) { it.set_stroke(Colour::new(r, g, b, a)); }
    fill_grey(it, white: f64, a: f64) { it.set_fill(Colour::new(white, white, white, a)); }
    stroke_grey(it, white: f64, a: f64) { it.set_stroke(Colour::new(white, white, white, a)); }
    fill_cmyk(it, c: f64, m: f64, y: f64, k: f64, a: f64) { it.set_fill(cmyk(c, m, y, k, a)); }
    stroke_cmyk(it, c: f64, m: f64, y: f64, k: f64, a: f64) { it.set_stroke(cmyk(c, m, y, k, a)); }
    fill_colour(it, colour: Id) { it.set_fill(colour_of(colour)); }
    stroke_colour(it, colour: Id) { it.set_stroke(colour_of(colour)); }
    fill_parts(it, parts: *const f64) { it.set_fill(read_colour(3, parts, None)); }
    stroke_parts(it, parts: *const f64) { it.set_stroke(read_colour(3, parts, None)); }
    along_line(it, colours: Id, a: Point, b: Point, on: u32) { it.colours(&kept::<Run>(colours).0.borrow(), Way::Line(a, b), (on & 1 != 0, on & 2 != 0)); }
    along_circles(it, colours: Id, a: Point, from: f64, b: Point, to: f64, on: u32) {
        it.colours(&kept::<Run>(colours).0.borrow(), Way::Circles(a, from, b, to), (on & 1 != 0, on & 2 != 0));
    }
    draw_image(it, r: Rect, image: Id) { if let Some(from) = canvas_of(image) { it.picture(&from, straight(r), false, 1.); } }
    draw_tiles(it, r: Rect, image: Id) { if let Some(from) = canvas_of(image) { it.tiles(&from, straight(r)); } }
    draw_layer(it, r: Rect, layer: Id) { if !layer.is_null() { it.picture(&kept::<Layer>(layer).picture(), straight(r), false, 1.); } }
    draw_layer_at(it, at: Point, layer: Id) { if !layer.is_null() { it.picture(&kept::<Layer>(layer).picture(), Rect { at, size: kept::<Layer>(layer).1.get() }, false, 1.); } }
    flush(it) { it.give(); }
    set_shadow(it, by: Size, far: f64) { it.set_shade(by, far, Some(Colour::new(0., 0., 0., 1. / 3.))); }
    set_shadow_colour(it, by: Size, far: f64, colour: Id) { it.set_shade(by, far, (!colour.is_null()).then(|| colour_of(colour))); }
    begin_layer(it, _more: Id) { it.begin_layer(); }
    begin_layer_in(it, r: Rect, _more: Id) { it.begin_layer(); let mut path = Path::default(); path.rect(r); it.clip_to(&path, false); }
    end_layer(it) { it.end_layer(); }
    set_text_matrix(it, by: Matrix) { it.text.set(by); }
    set_text_place(it, x: f64, y: f64) { it.text.set(Matrix { tx: x, ty: y, ..it.text.get() }); }
    set_text_mode(it, mode: i32) { it.now.borrow_mut().mode = mode; }
    set_font(it, font: Id) { let look = letters::look_of(font); it.now.borrow_mut().font = Some((look, 0)); }
    set_font_size(it, em: f64) { if let Some((look, _)) = &mut it.now.borrow_mut().font { look.em = em; } }
}
/// What is asked for and has no effect here: how finely things are drawn, and
/// ways of putting colours over each other but the usual one.
extern "C" fn hint(_: Id, _: usize) {}
extern "C" fn set_space(_: Id, _: Id) {}
extern "C" fn get_matrix(object: Id) -> Matrix {
    context(object).map_or(Matrix::SAME, Context::matrix)
}
extern "C" fn get_text_matrix(object: Id) -> Matrix {
    context(object).map_or(Matrix::SAME, |it| it.text.get())
}
extern "C" fn get_text_place(object: Id) -> Point {
    let by = get_text_matrix(object);
    Point { x: by.tx, y: by.ty }
}
extern "C" fn get_clip(object: Id) -> Rect {
    context(object).map_or(NOWHERE, Context::clip_bounds)
}
extern "C" fn copy_path(object: Id) -> Id {
    context(object).map_or(null_mut(), |it| path_id(it.path.borrow().clone()))
}
extern "C" fn has_no_path(object: Id) -> bool {
    context(object).is_none_or(|it| it.path.borrow().is_empty())
}
extern "C" fn path_place(object: Id) -> Point {
    context(object).and_then(|it| it.path.borrow().here()).unwrap_or_default()
}
extern "C" fn make_image(object: Id) -> Id {
    context(object).map_or(null_mut(), |it| image(Rc::new(it.seen())))
}
extern "C" fn context_width(object: Id) -> usize {
    context(object).map_or(0, |it| it.canvas.borrow().borrow().width)
}
extern "C" fn context_height(object: Id) -> usize {
    context(object).map_or(0, |it| it.canvas.borrow().borrow().height)
}
extern "C" fn context_data(object: Id) -> *mut u8 {
    context(object).map_or(null_mut(), |it| {
        it.give();
        it.given.get().0 as *mut u8
    })
}
extern "C" fn context_release(object: Id) {
    if let Some(it) = context(object) {
        // Who gave the memory looks there when it has let go of this.
        it.give();
        objc::release(object);
    }
}
extern "C" fn retain(object: Id) -> Id {
    objc::retain(object)
}
extern "C" fn release(object: Id) {
    objc::release(object);
}
extern "C" fn main_screen() -> u32 {
    1
}
extern "C" fn screen_bounds(_: u32) -> Rect {
    Rect::new(0., 0., 1024., 768.)
}
extern "C" fn text_of_rect(r: Rect) -> Id {
    let n = number::written;
    found::text_id(&alloc::format!("{{{{{}, {}}}, {{{}, {}}}}}", n(r.at.x), n(r.at.y), n(r.size.width), n(r.size.height)))
}
extern "C" fn text_of_two(a: f64, b: f64) -> Id {
    found::text_id(&alloc::format!("{{{}, {}}}", number::written(a), number::written(b)))
}
fn numbers<const N: usize>(text: Id) -> [f64; N] {
    let text = shown(text);
    let mut all = text.split(|c: char| !(c.is_ascii_digit() || "+-.eE".contains(c))).filter(|part| !part.is_empty()).map(|part| part.parse().unwrap_or(0.));
    [(); N].map(|()| all.next().unwrap_or(0.))
}
extern "C" fn rect_of_text(text: Id) -> Rect {
    let [x, y, w, h] = numbers(text);
    Rect::new(x, y, w, h)
}
extern "C" fn two_of_text(text: Id) -> Point {
    let [x, y] = numbers(text);
    Point { x, y }
}

macro_rules! names {
    ($asked:expr; $($($name:literal)|+ $what:path;)*) => {
        match $asked {
            $($($name)|+ => $what as *const (),)*
            _ => return None,
        }
    };
}
pub(crate) use names;

pub fn find_name(name: &str) -> Option<*const ()> {
    let name = name.strip_prefix('_')?;
    Some(match name {
        "CGRectZero" | "NSZeroRect" => found::value(Rect::default()),
        "CGPointZero" | "CGSizeZero" | "NSZeroPoint" | "NSZeroSize" => found::value(Point::default()),
        "CGRectNull" => found::value(NOWHERE),
        "CGRectInfinite" => found::value(Rect::new(-f64::MAX / 2., -f64::MAX / 2., f64::MAX, f64::MAX)),
        "CGAffineTransformIdentity" => found::value(Matrix::SAME),
        "kCGColorSpaceSRGB" | "kCGColorSpaceGenericRGB" | "kCGColorSpaceDisplayP3" | "kCGColorSpaceGenericGray" | "kCGColorSpaceGenericGrayGamma2_2" | "kCGColorSpaceGenericCMYK"
        | "kCGColorSpaceGenericRGBLinear" | "kCGColorWhite" | "kCGColorBlack" | "kCGColorClear" => found::constant(name),
        _ => names! { name;
            "CGRectMake" | "NSMakeRect" rect_make; "CGRectInset" | "NSInsetRect" rect_inset; "CGRectOffset" | "NSOffsetRect" rect_offset; "CGRectStandardize" rect_straight;
            "CGRectIntersection" rect_common; "NSIntersectionRect" ns_common; "CGRectUnion" | "NSUnionRect" rect_both; "CGRectIntersectsRect" | "NSIntersectsRect" rects_meet;
            "CGRectContainsPoint" rect_has; "CGRectContainsRect" | "NSContainsRect" rect_has_rect; "NSPointInRect" | "NSMouseInRect" ns_has; "CGRectEqualToRect" | "NSEqualRects" rect_same;
            "CGRectIsEmpty" rect_is_empty; "NSIsEmptyRect" ns_is_empty; "CGRectIsNull" rect_is_nowhere; "CGRectIntegral" | "NSIntegralRect" rect_whole;
            "CGRectGetMinX" left; "CGRectGetMidX" middle_x; "CGRectGetMaxX" right; "CGRectGetMinY" low; "CGRectGetMidY" middle_y; "CGRectGetMaxY" top; "CGRectGetWidth" wide; "CGRectGetHeight" high;
            "CGRectDivide" | "NSDivideRect" divide; "CGPointEqualToPoint" | "NSEqualPoints" point_same; "CGSizeEqualToSize" | "NSEqualSizes" size_same;
            "NSStringFromRect" | "NSStringFromCGRect" text_of_rect; "NSStringFromPoint" | "NSStringFromSize" text_of_two; "NSRectFromString" rect_of_text; "NSPointFromString" | "NSSizeFromString" two_of_text;
            "CGAffineTransformMake" matrix_make; "CGAffineTransformMakeTranslation" matrix_moves; "CGAffineTransformMakeScale" matrix_scales; "CGAffineTransformMakeRotation" matrix_turns;
            "CGAffineTransformTranslate" matrix_move; "CGAffineTransformScale" matrix_scale; "CGAffineTransformRotate" matrix_turn; "CGAffineTransformConcat" matrix_both;
            "CGAffineTransformInvert" matrix_back; "CGAffineTransformEqualToTransform" matrix_same; "CGAffineTransformIsIdentity" matrix_is_same;
            "CGPointApplyAffineTransform" point_by; "CGSizeApplyAffineTransform" size_by; "CGRectApplyAffineTransform" rect_by;
            "CGPathCreateMutable" path_new; "CGPathCreateWithRect" path_rect; "CGPathCreateWithEllipseInRect" path_oval; "CGPathCreateWithRoundedRect" path_round;
            "CGPathCreateCopy" | "CGPathCreateMutableCopy" path_copy; "CGPathCreateCopyByTransformingPath" | "CGPathCreateMutableCopyByTransformingPath" path_copy_by;
            "CGPathMoveToPoint" path_go; "CGPathAddLineToPoint" path_line; "CGPathAddCurveToPoint" path_curve; "CGPathAddQuadCurveToPoint" path_bow; "CGPathCloseSubpath" path_close;
            "CGPathAddRect" path_add_rect; "CGPathAddEllipseInRect" path_add_oval; "CGPathAddRoundedRect" path_add_round; "CGPathAddLines" path_add_lines; "CGPathAddArc" path_arc; "CGPathAddPath" path_add;
            "CGPathAddArcToPoint" path_arc_to; "CGPathAddRelativeArc" path_arc_by; "CGPathAddRects" path_add_rects;
            "CGPathIsEmpty" path_is_empty; "CGPathGetCurrentPoint" path_here; "CGPathGetBoundingBox" | "CGPathGetPathBoundingBox" path_bounds; "CGPathEqualToPath" path_same; "CGPathContainsPoint" path_has;
            "CGPathCreateCopyByDashingPath" path_dashed; "CGPathCreateCopyByStrokingPath" path_stroked; "CGPathApply" path_each;
            "CGColorCreate" ink_new; "CGColorCreateGenericRGB" | "CGColorCreateSRGB" ink_rgb; "CGColorCreateGenericGray" ink_grey; "CGColorCreateCopyWithAlpha" ink_alpha; "CGColorGetConstantColor" ink_named;
            "CGColorGetAlpha" ink_get_alpha; "CGColorGetComponents" ink_parts; "CGColorGetNumberOfComponents" ink_count; "CGColorGetColorSpace" ink_space; "CGColorEqualToColor" ink_same;
            "CGColorSpaceCreateDeviceRGB" space_rgb; "CGColorSpaceCreateDeviceGray" space_grey; "CGColorSpaceCreateDeviceCMYK" space_cmyk; "CGColorSpaceCreateWithName" space_named;
            "CGColorSpaceGetNumberOfComponents" space_parts; "CGColorSpaceGetModel" space_model; "CGColorSpaceGetColorTableCount" space_table_count; "CGColorSpaceGetColorTable" space_table;
            "CGGradientCreateWithColorComponents" run_of_parts; "CGGradientCreateWithColors" run_of_colours;
            "CGImageCreate" image_new; "CGImageGetWidth" image_width; "CGImageGetHeight" image_height; "CGImageCreateWithImageInRect" image_cut; "CGImageCreateWithMaskingColors" image_without;
            "CGDataProviderCreateWithCFData" provider_of_data; "CGDataProviderCreateWithData" provider_of_bytes;
            "CGBitmapContextCreate" context_new; "CGBitmapContextCreateImage" make_image; "CGBitmapContextGetWidth" context_width; "CGBitmapContextGetHeight" context_height; "CGBitmapContextGetData" context_data;
            "CGContextSaveGState" save; "CGContextRestoreGState" restore; "CGContextTranslateCTM" move_by; "CGContextScaleCTM" scale_by; "CGContextRotateCTM" turn_by; "CGContextConcatCTM" concat;
            "CGContextGetCTM" get_matrix; "CGContextBeginPath" begin_path; "CGContextMoveToPoint" go; "CGContextAddLineToPoint" line; "CGContextClosePath" close; "CGContextAddRect" add_rect;
            "CGContextAddEllipseInRect" add_oval; "CGContextAddLines" add_lines; "CGContextAddPath" add_path; "CGContextAddCurveToPoint" curve; "CGContextAddQuadCurveToPoint" bow; "CGContextAddArc" arc;
            "CGContextAddArcToPoint" arc_to; "CGContextAddRects" add_rects; "CGContextClipToRects" clip_rects; "CGContextFillRects" fill_rects; "CGContextDrawTiledImage" draw_tiles;
            "CGLayerCreateWithContext" layer_new; "CGLayerGetSize" layer_size; "CGLayerGetContext" layer_context; "CGContextDrawLayerInRect" draw_layer; "CGContextDrawLayerAtPoint" draw_layer_at;
            "CGPointCreateDictionaryRepresentation" point_said; "CGSizeCreateDictionaryRepresentation" size_said; "CGRectCreateDictionaryRepresentation" rect_said;
            "CGPointMakeWithDictionaryRepresentation" point_read; "CGSizeMakeWithDictionaryRepresentation" size_read; "CGRectMakeWithDictionaryRepresentation" rect_read;
            "CGContextFillPath" fill; "CGContextEOFillPath" fill_odd; "CGContextStrokePath" stroke; "CGContextDrawPath" draw_path; "CGContextClip" clip; "CGContextEOClip" clip_odd; "CGContextClipToRect" clip_rect;
            "CGContextFillRect" fill_rect; "CGContextFillEllipseInRect" fill_oval; "CGContextStrokeRect" stroke_rect; "CGContextStrokeRectWithWidth" stroke_rect_wide; "CGContextStrokeEllipseInRect" stroke_oval;
            "CGContextStrokeLineSegments" stroke_pairs; "CGContextClearRect" clear_rect; "CGContextReplacePathWithStrokedPath" stroked_path;
            "CGContextSetLineWidth" set_width; "CGContextSetLineCap" set_cap; "CGContextSetLineJoin" set_join; "CGContextSetMiterLimit" set_miter; "CGContextSetLineDash" set_dash; "CGContextSetAlpha" set_alpha;
            "CGContextSetRGBFillColor" fill_rgb; "CGContextSetRGBStrokeColor" stroke_rgb; "CGContextSetGrayFillColor" fill_grey; "CGContextSetGrayStrokeColor" stroke_grey;
            "CGContextSetCMYKFillColor" fill_cmyk; "CGContextSetCMYKStrokeColor" stroke_cmyk; "CGContextSetFillColorWithColor" fill_colour; "CGContextSetStrokeColorWithColor" stroke_colour;
            "CGContextSetFillColor" fill_parts; "CGContextSetStrokeColor" stroke_parts; "CGContextSetFillColorSpace" | "CGContextSetStrokeColorSpace" set_space;
            "CGContextDrawLinearGradient" along_line; "CGContextDrawRadialGradient" along_circles; "CGContextDrawImage" draw_image; "CGContextFlush" | "CGContextSynchronize" flush;
            "CGContextSetTextMatrix" set_text_matrix; "CGContextGetTextMatrix" get_text_matrix; "CGContextSetTextPosition" set_text_place; "CGContextGetTextPosition" get_text_place;
            "CGContextSetTextDrawingMode" set_text_mode; "CGContextSetFont" set_font; "CGContextSetFontSize" set_font_size;
            "CGContextGetClipBoundingBox" get_clip; "CGContextCopyPath" copy_path; "CGContextIsPathEmpty" has_no_path; "CGContextGetPathCurrentPoint" path_place;
            "CGContextSetShouldAntialias" | "CGContextSetAllowsAntialiasing" | "CGContextSetInterpolationQuality" | "CGContextSetBlendMode" | "CGContextSetShouldSmoothFonts" | "CGContextSetFlatness"
            | "CGContextSetShouldSubpixelPositionFonts" | "CGContextSetShouldSubpixelQuantizeFonts" | "CGContextSetRenderingIntent" hint;
            "CGContextSetShadow" set_shadow; "CGContextSetShadowWithColor" set_shadow_colour; "CGContextBeginTransparencyLayer" begin_layer; "CGContextBeginTransparencyLayerWithRect" begin_layer_in;
            "CGContextEndTransparencyLayer" end_layer; "CGContextShowGlyphsAtPositions" letters::show_at; "CGContextShowGlyphsWithAdvances" letters::show_along; "CGContextShowGlyphs" letters::show_glyphs;
            "CGContextRelease" context_release; "CGMainDisplayID" main_screen; "CGDisplayBounds" screen_bounds;
            "CGPathRetain" | "CGColorRetain" | "CGColorSpaceRetain" | "CGGradientRetain" | "CGImageRetain" | "CGContextRetain" | "CGDataProviderRetain" | "CGLayerRetain" retain;
            "CGPathRelease" | "CGColorRelease" | "CGColorSpaceRelease" | "CGGradientRelease" | "CGImageRelease" | "CGDataProviderRelease" | "CGLayerRelease" release;
        },
    })
}
