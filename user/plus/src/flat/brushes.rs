//! Brushes and pens.

use alloc::{rc::Rc, vec::Vec};

use wolfos_cocoa::paint::Canvas;
use wolfos_cocoa::path::Path;
use wolfos_cocoa::shape::{Matrix, Point, Rect};

use super::pictures::{Attributes, Image};
use super::shapes::{SAME, Whole, as_field, follow, maybe_matrix, spots, spots_i, turn};
use super::*;
use crate::brush::{Blend, Brush, HATCHES, Line, Star, Tiles, Wrap, strong};
use crate::path::{Field, Shape, Spot, around, spot};
use crate::pen::{self, End, Own};
use crate::region::fine;

/// A brush, and where it lies.
#[derive(Clone)]
pub struct Paint {
    pub brush: Brush,
    pub by: Matrix,
    /// The picture of tiles as it was given.
    pub image: Option<Rc<Image>>,
    /// The path of a star, and the colours its edge was given.
    path: Option<Rc<Shape>>,
    edge: Vec<u32>,
}
impl Known for Paint { const KIND: u32 = 0x5061_696e; }
impl Paint {
    pub fn plain(colour: u32) -> Self {
        Self::of(Brush::Plain(colour))
    }
    fn of(brush: Brush) -> Self {
        Self { brush, by: SAME, image: None, path: None, edge: Vec::new() }
    }
}
fn line_of(at: Its<Paint>) -> Result<&'static mut Line, u32> {
    match &mut on(at)?.brush { Brush::Line(line) => Ok(line), _ => Err(INVALID) }
}
fn star_of(at: Its<Paint>) -> Result<&'static mut Star, u32> {
    match &mut on(at)?.brush { Brush::Star(star) => Ok(star), _ => Err(INVALID) }
}
fn wrap(number: u32) -> Result<Wrap, u32> {
    Wrap::of(number).ok_or(INVALID)
}

flat! {
    fn GdipCloneBrush(from: Its<Paint>, to: *mut Its<Paint>) { make(to, on(from)?.clone())?; }
    fn GdipDeleteBrush(at: Its<Paint>) { end(at)?; }
    fn GdipGetBrushType(at: Its<Paint>, to: *mut u32) { put(to, match on(at)?.brush { Brush::Plain(_) => 0, Brush::Hatch(..) => 1, Brush::Tiles(_) => 2, Brush::Star(_) => 3, Brush::Line(_) => 4 })?; }
    fn GdipCreateSolidFill(colour: u32, to: *mut Its<Paint>) { make(to, Paint::plain(colour))?; }
    fn GdipSetSolidFillColor(at: Its<Paint>, colour: u32) { let Brush::Plain(c) = &mut on(at)?.brush else { return Err(INVALID) }; *c = colour; }
    fn GdipGetSolidFillColor(at: Its<Paint>, to: *mut u32) { let Brush::Plain(c) = on(at)?.brush else { return Err(INVALID) }; put(to, c)?; }
    fn GdipCreateHatchBrush(style: u32, front: u32, back: u32, to: *mut Its<Paint>) { if style >= HATCHES { return Err(INVALID) } make(to, Paint::of(Brush::Hatch(style, front, back)))?; }
    fn GdipGetHatchStyle(at: Its<Paint>, to: *mut u32) { let Brush::Hatch(style, ..) = on(at)?.brush else { return Err(INVALID) }; put(to, style)?; }
    fn GdipGetHatchForegroundColor(at: Its<Paint>, to: *mut u32) { let Brush::Hatch(_, c, _) = on(at)?.brush else { return Err(INVALID) }; put(to, c)?; }
    fn GdipGetHatchBackgroundColor(at: Its<Paint>, to: *mut u32) { let Brush::Hatch(_, _, c) = on(at)?.brush else { return Err(INVALID) }; put(to, c)?; }
}

/// Tiles from a part of a picture.
fn tiles(image: Its<Image>, how: u32, part: Option<Field>, attributes: Its<Attributes>) -> Result<Paint, u32> {
    let image = on(image)?;
    let effect = if attributes.is_null() { None } else { Some(on(attributes)?.of(1).clone()) };
    let (mut how, mut whole) = (wrap(how)?, Rect::new(0., 0., image.width as f64, image.height as f64));
    if !attributes.is_null() {
        how = on(attributes)?.wrap;
    }
    if let Some(part) = part {
        whole = whole.common(&fine(part));
    }
    let (left, top, width, height) = (whole.at.x as usize, whole.at.y as usize, whole.size.width as usize, whole.size.height as usize);
    let mut picture = Canvas::new(width, height).ok_or(INVALID)?;
    for y in 0..height {
        for x in 0..width {
            let c = image.pixel(left + x, top + y);
            picture.pixels[y * width + x] = strong(effect.as_ref().map_or(c, |e| e.of(c)));
        }
    }
    let image = if part.is_none() { image.copy() } else { image.part([left, top, width, height], image.format)? };
    Ok(Paint { image: Some(Rc::new(image)), ..Paint::of(Brush::Tiles(Tiles { picture: Rc::new(picture), wrap: how })) })
}
flat! {
    fn GdipCreateTexture(image: Its<Image>, how: u32, to: *mut Its<Paint>) { make(to, tiles(image, how, None, ptr::null_mut())?)?; }
    fn GdipCreateTexture2(image: Its<Image>, how: u32, x: f32, y: f32, w: f32, h: f32, to: *mut Its<Paint>) { make(to, tiles(image, how, Some(crate::path::field(x, y, w, h)), ptr::null_mut())?)?; }
    fn GdipCreateTexture2I(image: Its<Image>, how: u32, x: i32, y: i32, w: i32, h: i32, to: *mut Its<Paint>) { make(to, tiles(image, how, Some(as_field([x, y, w, h])), ptr::null_mut())?)?; }
    fn GdipCreateTextureIA(image: Its<Image>, how: Its<Attributes>, x: f32, y: f32, w: f32, h: f32, to: *mut Its<Paint>) { make(to, tiles(image, 0, Some(crate::path::field(x, y, w, h)), how)?)?; }
    fn GdipCreateTextureIAI(image: Its<Image>, how: Its<Attributes>, x: i32, y: i32, w: i32, h: i32, to: *mut Its<Paint>) { make(to, tiles(image, 0, Some(as_field([x, y, w, h])), how)?)?; }
    fn GdipGetTextureImage(at: Its<Paint>, to: *mut Its<Image>) { make(to, on(at)?.image.as_ref().ok_or(INVALID)?.copy())?; }
    fn GdipSetTextureWrapMode(at: Its<Paint>, how: u32) { let Brush::Tiles(tiles) = &mut on(at)?.brush else { return Err(INVALID) }; tiles.wrap = wrap(how)?; }
    fn GdipGetTextureWrapMode(at: Its<Paint>, to: *mut u32) { let Brush::Tiles(tiles) = &on(at)?.brush else { return Err(INVALID) }; put(to, tiles.wrap as u32)?; }
}

/// Where each kind lies, by the same functions with a name of its own each.
macro_rules! placed {
    ($($set:ident $get:ident $reset:ident $multiply:ident $translate:ident $scale:ident $rotate:ident;)*) => { flat! { $(
        fn $set(at: Its<Paint>, by: Its<Matrix>) { on(at)?.by = *on(by)?; }
        fn $get(at: Its<Paint>, to: Its<Matrix>) { *on(to)? = on(at)?.by; }
        fn $reset(at: Its<Paint>) { on(at)?.by = SAME; }
        fn $multiply(at: Its<Paint>, by: Its<Matrix>, order: u32) { follow(&mut on(at)?.by, maybe_matrix(by)?, order)?; }
        fn $translate(at: Its<Paint>, x: f32, y: f32, order: u32) { follow(&mut on(at)?.by, Matrix::move_by(x.into(), y.into()), order)?; }
        fn $scale(at: Its<Paint>, x: f32, y: f32, order: u32) { follow(&mut on(at)?.by, Matrix::scale(x.into(), y.into()), order)?; }
        fn $rotate(at: Its<Paint>, angle: f32, order: u32) { follow(&mut on(at)?.by, turn(angle), order)?; }
    )* } };
}
placed! {
    GdipSetTextureTransform GdipGetTextureTransform GdipResetTextureTransform GdipMultiplyTextureTransform GdipTranslateTextureTransform GdipScaleTextureTransform GdipRotateTextureTransform;
    GdipSetLineTransform GdipGetLineTransform GdipResetLineTransform GdipMultiplyLineTransform GdipTranslateLineTransform GdipScaleLineTransform GdipRotateLineTransform;
    GdipSetPathGradientTransform GdipGetPathGradientTransform GdipResetPathGradientTransform GdipMultiplyPathGradientTransform GdipTranslatePathGradientTransform GdipScalePathGradientTransform GdipRotatePathGradientTransform;
}

fn between(a: Spot, b: Spot, one: u32, two: u32, how: u32) -> Result<Paint, u32> {
    let how = wrap(how)?;
    if how == Wrap::Clamp {
        return Err(INVALID);
    }
    if a == b {
        return Err(NO_MEMORY);
    }
    Ok(Paint::of(Brush::Line(Line { rect: fine(around(&[a, b])), from: a.fine(), to: b.fine(), colours: (one, two), wrap: how, blend: Blend::default(), gamma: false })))
}
fn angled(r: Field, one: u32, two: u32, angle: f32, scales: bool, how: u32) -> Result<Paint, u32> {
    let how = wrap(how)?;
    if how == Wrap::Clamp {
        return Err(INVALID);
    }
    if r.width == 0. || r.height == 0. {
        return Err(NO_MEMORY);
    }
    Ok(Paint::of(Brush::Line(Line::turned(fine(r), angle.into(), scales, (one, two), how))))
}
/// A `LinearGradientMode`: across, down, and from corner to corner.
fn mode(r: Field, one: u32, two: u32, mode: u32, how: u32) -> Result<Paint, u32> {
    let angle = *[0., 90., 45., 135.].get(mode as usize).ok_or(INVALID)?;
    angled(r, one, two, angle, mode >= 2, how)
}
/// Factors and where they are, or colours, as a program gives them.
fn pairs<T: Copy>(values: *const T, places: *const f32, count: i32) -> Result<Vec<(f32, T)>, u32> {
    if count < 1 {
        return Err(INVALID);
    }
    let all: Vec<_> = list(places, count)?.iter().copied().zip(list(values, count)?.iter().copied()).collect();
    let ordered = all.windows(2).all(|w| w[0].0 <= w[1].0);
    if count > 1 && !(ordered && all[0].0 == 0. && all[count as usize - 1].0 == 1.) { Err(INVALID) } else { Ok(all) }
}
fn give_pairs<T: Copy>(all: &[(f32, T)], values: *mut T, places: *mut f32, count: i32) -> Done {
    if (count.max(0) as usize) < all.len() {
        return Err(TOO_SMALL);
    }
    give(&all.iter().map(|one| one.1).collect::<Vec<_>>(), values)?;
    give(&all.iter().map(|one| one.0).collect::<Vec<_>>(), places)
}
fn factors(blend: &Blend) -> &[(f32, f32)] {
    match blend { Blend::Factors(all) => all, Blend::Colours(_) => &[] }
}
fn colours(blend: &Blend) -> &[(f32, u32)] {
    match blend { Blend::Colours(all) => all, Blend::Factors(_) => &[] }
}
macro_rules! blended {
    ($($of:ident: $set:ident $get:ident $count:ident $preset:ident $presets:ident $preset_count:ident $bell:ident $tent:ident $gamma:ident $get_gamma:ident;)*) => { flat! { $(
        fn $set(at: Its<Paint>, values: *const f32, places: *const f32, count: i32) { $of(at)?.blend = Blend::Factors(pairs(values, places, count)?); }
        fn $get(at: Its<Paint>, values: *mut f32, places: *mut f32, count: i32) { give_pairs(factors(&$of(at)?.blend), values, places, count)?; }
        fn $count(at: Its<Paint>, to: *mut i32) { put(to, factors(&$of(at)?.blend).len() as i32)?; }
        fn $preset(at: Its<Paint>, values: *const u32, places: *const f32, count: i32) { if count < 2 { return Err(INVALID) } $of(at)?.blend = Blend::Colours(pairs(values, places, count)?); }
        fn $presets(at: Its<Paint>, values: *mut u32, places: *mut f32, count: i32) { give_pairs(colours(&$of(at)?.blend), values, places, count)?; }
        fn $preset_count(at: Its<Paint>, to: *mut i32) { put(to, colours(&$of(at)?.blend).len() as i32)?; }
        fn $bell(at: Its<Paint>, focus: f32, scale: f32) { if !(0. ..=1.).contains(&focus) || !(0. ..=1.).contains(&scale) { return Err(INVALID) } $of(at)?.blend = Blend::bell(focus, scale); }
        fn $tent(at: Its<Paint>, focus: f32, scale: f32) { if !(0. ..=1.).contains(&focus) || !(0. ..=1.).contains(&scale) { return Err(INVALID) } $of(at)?.blend = Blend::tent(focus, scale); }
        fn $gamma(at: Its<Paint>, on: i32) { $of(at)?.gamma = on != 0; }
        fn $get_gamma(at: Its<Paint>, to: *mut i32) { put(to, $of(at)?.gamma.into())?; }
    )* } };
}
blended! {
    line_of: GdipSetLineBlend GdipGetLineBlend GdipGetLineBlendCount GdipSetLinePresetBlend GdipGetLinePresetBlend GdipGetLinePresetBlendCount GdipSetLineSigmaBlend GdipSetLineLinearBlend GdipSetLineGammaCorrection GdipGetLineGammaCorrection;
    star_of: GdipSetPathGradientBlend GdipGetPathGradientBlend GdipGetPathGradientBlendCount GdipSetPathGradientPresetBlend GdipGetPathGradientPresetBlend GdipGetPathGradientPresetBlendCount GdipSetPathGradientSigmaBlend GdipSetPathGradientLinearBlend GdipSetPathGradientGammaCorrection GdipGetPathGradientGammaCorrection;
}
fn rect_of(r: Rect) -> Field {
    crate::path::field(r.at.x as f32, r.at.y as f32, r.size.width as f32, r.size.height as f32)
}
fn give_whole(r: Rect, to: *mut Whole) -> Done {
    put(to, [r.at.x, r.at.y, r.size.width, r.size.height].map(|n| n as i32))
}
flat! {
    fn GdipCreateLineBrush(a: *const Spot, b: *const Spot, one: u32, two: u32, how: u32, to: *mut Its<Paint>) { make(to, between(get(a)?, get(b)?, one, two, how)?)?; }
    fn GdipCreateLineBrushI(a: *const [i32; 2], b: *const [i32; 2], one: u32, two: u32, how: u32, to: *mut Its<Paint>) { make(to, between(spots_i(a, 1)?[0], spots_i(b, 1)?[0], one, two, how)?)?; }
    fn GdipCreateLineBrushFromRect(r: *const Field, one: u32, two: u32, way: u32, how: u32, to: *mut Its<Paint>) { make(to, mode(get(r)?, one, two, way, how)?)?; }
    fn GdipCreateLineBrushFromRectI(r: *const Whole, one: u32, two: u32, way: u32, how: u32, to: *mut Its<Paint>) { make(to, mode(as_field(get(r)?), one, two, way, how)?)?; }
    fn GdipCreateLineBrushFromRectWithAngle(r: *const Field, one: u32, two: u32, angle: f32, scales: i32, how: u32, to: *mut Its<Paint>) { make(to, angled(get(r)?, one, two, angle, scales != 0, how)?)?; }
    fn GdipCreateLineBrushFromRectWithAngleI(r: *const Whole, one: u32, two: u32, angle: f32, scales: i32, how: u32, to: *mut Its<Paint>) { make(to, angled(as_field(get(r)?), one, two, angle, scales != 0, how)?)?; }
    fn GdipSetLineColors(at: Its<Paint>, one: u32, two: u32) { line_of(at)?.colours = (one, two); }
    fn GdipGetLineColors(at: Its<Paint>, to: *mut [u32; 2]) { put(to, line_of(at)?.colours.into())?; }
    fn GdipGetLineRect(at: Its<Paint>, to: *mut Field) { put(to, rect_of(line_of(at)?.rect))?; }
    fn GdipGetLineRectI(at: Its<Paint>, to: *mut Whole) { give_whole(line_of(at)?.rect, to)?; }
    fn GdipSetLineWrapMode(at: Its<Paint>, how: u32) { let how = wrap(how)?; if how == Wrap::Clamp { return Err(INVALID) } line_of(at)?.wrap = how; }
    fn GdipGetLineWrapMode(at: Its<Paint>, to: *mut u32) { put(to, line_of(at)?.wrap as u32)?; }
}

const WHITE: u32 = 0xffff_ffff;
/// Colours from the corners of a path to its middle.
fn star(shape: Shape, how: Wrap, inner: u32) -> Result<Paint, u32> {
    let corners: Vec<Point> = shape.path(&SAME).runs(0.1).into_iter().next().ok_or(NO_MEMORY)?.points;
    if corners.len() < 2 {
        return Err(NO_MEMORY);
    }
    let count = corners.len() as f64;
    let middle = Point { x: corners.iter().map(|p| p.x).sum::<f64>() / count, y: corners.iter().map(|p| p.y).sum::<f64>() / count };
    let rect = fine(shape.bounds(&SAME));
    let edge = corners.into_iter().map(|p| (p, WHITE)).collect();
    let brush = Brush::Star(Star { edge, rect, middle, inner, wrap: how, blend: Blend::default(), gamma: false, focus: (0., 0.) });
    Ok(Paint { path: Some(Rc::new(shape)), edge: [WHITE].to_vec(), ..Paint::of(brush) })
}
fn cornered(points: &[Spot], how: u32) -> Result<Paint, u32> {
    let mut shape = Shape::default();
    shape.polygon(points);
    star(shape, wrap(how)?, 0xff00_0000)
}
/// The colours of all corners, from as many as were given; beyond them the last.
fn edge(paint: &mut Paint) {
    let corners: Vec<Point> = paint.path.iter().flat_map(|s| s.points.iter().map(|p| p.fine())).collect();
    let given = &paint.edge;
    let Brush::Star(star) = &mut paint.brush else { return };
    // Between two corners of the path a curve's own are in between.
    let mut last = 0;
    for one in &mut star.edge {
        if let Some(n) = corners.iter().skip(last).position(|p| *p == one.0) {
            last += n;
        }
        one.1 = given.get(last).or(given.last()).copied().unwrap_or(WHITE);
    }
}
flat! {
    fn GdipCreatePathGradient(points: *const Spot, count: i32, how: u32, to: *mut Its<Paint>) { make(to, cornered(&spots(points, count)?, how)?)?; }
    fn GdipCreatePathGradientI(points: *const [i32; 2], count: i32, how: u32, to: *mut Its<Paint>) { make(to, cornered(&spots_i(points, count)?, how)?)?; }
    fn GdipCreatePathGradientFromPath(path: Its<Shape>, to: *mut Its<Paint>) { make(to, star(on(path)?.clone(), Wrap::Clamp, WHITE)?)?; }
    fn GdipGetPathGradientCenterColor(at: Its<Paint>, to: *mut u32) { put(to, star_of(at)?.inner)?; }
    fn GdipSetPathGradientCenterColor(at: Its<Paint>, colour: u32) { star_of(at)?.inner = colour; }
    fn GdipGetPathGradientCenterPoint(at: Its<Paint>, to: *mut Spot) { put(to, Spot::of(star_of(at)?.middle))?; }
    fn GdipGetPathGradientCenterPointI(at: Its<Paint>, to: *mut [i32; 2]) { let p = star_of(at)?.middle; put(to, [p.x as i32, p.y as i32])?; }
    fn GdipSetPathGradientCenterPoint(at: Its<Paint>, p: *const Spot) { star_of(at)?.middle = get(p)?.fine(); }
    fn GdipSetPathGradientCenterPointI(at: Its<Paint>, p: *const [i32; 2]) { let [x, y] = get(p)?; star_of(at)?.middle = spot(x as f32, y as f32).fine(); }
    fn GdipGetPathGradientRect(at: Its<Paint>, to: *mut Field) { put(to, rect_of(star_of(at)?.rect))?; }
    fn GdipGetPathGradientRectI(at: Its<Paint>, to: *mut Whole) { give_whole(star_of(at)?.rect, to)?; }
    fn GdipGetPathGradientPointCount(at: Its<Paint>, to: *mut i32) { star_of(at)?; put(to, on(at)?.path.as_ref().map_or(0, |s| s.points.len() as i32))?; }
    fn GdipGetPathGradientSurroundColorCount(at: Its<Paint>, to: *mut i32) { star_of(at)?; put(to, on(at)?.path.as_ref().map_or(0, |s| s.points.len() as i32))?; }
    fn GdipSetPathGradientSurroundColorsWithCount(at: Its<Paint>, from: *const u32, count: *mut i32) {
        star_of(at)?;
        let given = list(from, get(count)?)?;
        let paint = on(at)?;
        if given.is_empty() || given.len() > paint.path.as_ref().map_or(0, |s| s.points.len()) { return Err(INVALID) }
        paint.edge = given.to_vec();
        edge(paint);
    }
    fn GdipGetPathGradientSurroundColorsWithCount(at: Its<Paint>, to: *mut u32, count: *mut i32) {
        star_of(at)?;
        let paint = on(at)?;
        if (get(count)?.max(0) as usize) < paint.edge.len() { return Err(TOO_SMALL) }
        give(&paint.edge, to)?;
        put(count, paint.edge.len() as i32)?;
    }
    fn GdipGetPathGradientPath(at: Its<Paint>, to: Its<Shape>) { *on(to)? = Shape::clone(on(at)?.path.as_ref().ok_or(INVALID)?); }
    fn GdipSetPathGradientPath(at: Its<Paint>, path: Its<Shape>) { let old = star_of(at)?; *on(at)? = star(on(path)?.clone(), old.wrap, old.inner)?; }
    fn GdipSetPathGradientWrapMode(at: Its<Paint>, how: u32) { star_of(at)?.wrap = wrap(how)?; }
    fn GdipGetPathGradientWrapMode(at: Its<Paint>, to: *mut u32) { put(to, star_of(at)?.wrap as u32)?; }
    fn GdipSetPathGradientFocusScales(at: Its<Paint>, x: f32, y: f32) { star_of(at)?.focus = (x, y); }
    fn GdipGetPathGradientFocusScales(at: Its<Paint>, x: *mut f32, y: *mut f32) { let f = star_of(at)?.focus; put(x, f.0)?; put(y, f.1)?; }
}

#[derive(Clone)]
pub struct Pen {
    pub paint: Paint,
    pub width: f32,
    /// World units, or units of a page.
    pub unit: u32,
    pub by: Matrix,
    pub align: u32,
    pub line: pen::Line,
    style: u32,
}
impl Known for Pen { const KIND: u32 = 0x5065_6e20; }
impl Pen {
    pub fn new(paint: Paint, width: f32, unit: u32) -> Result<Self, u32> {
        if unit > 6 || unit == 1 {
            return Err(INVALID);
        }
        let line = pen::Line { width: 1., join: 0, miter: 10., start: End::FLAT, end: End::FLAT, between: 0, dashes: Vec::new(), offset: 0. };
        Ok(Self { paint, width, unit, by: SAME, align: 0, line, style: 0 })
    }
    /// What it leaves along a path, in the path's own units.
    pub fn outline(&self, path: &Path, fine: f64) -> Path {
        self.wide(path, f64::from(self.width.max(0.001)), fine)
    }
    pub fn wide(&self, path: &Path, width: f64, fine: f64) -> Path {
        let line = pen::Line { width, ..self.line.clone() };
        let by = Matrix { tx: 0., ty: 0., ..self.by };
        // A pen that is no circle: go along where it would be one.
        match by.back().filter(|_| by != SAME) {
            Some(back) => line.outline(&path.moved(&back), fine).moved(&by),
            None => line.outline(path, fine),
        }
    }
}
fn cap_of(at: Its<Cap>) -> Result<End, u32> {
    Ok(if at.is_null() { End::FLAT } else { End::Own(Rc::new(on(at)?.clone())) })
}
fn known(cap: u32) -> Result<End, u32> {
    if End::known(cap) { Ok(End::Known(cap)) } else { Err(INVALID) }
}
/// 0xff is `LineCapCustom`.
fn number(end: &End) -> u32 {
    match end { End::Known(n) => *n, End::Own(_) => 0xff }
}
fn give_cap(end: &End, to: *mut Its<Cap>) -> Done {
    match end { End::Own(own) => make(to, Cap::clone(own)), End::Known(_) => put(to, ptr::null_mut()) }
}
flat! {
    fn GdipCreatePen1(colour: u32, width: f32, unit: u32, to: *mut Its<Pen>) { make(to, Pen::new(Paint::plain(colour), width, unit)?)?; }
    fn GdipCreatePen2(brush: Its<Paint>, width: f32, unit: u32, to: *mut Its<Pen>) { make(to, Pen::new(on(brush)?.clone(), width, unit)?)?; }
    fn GdipClonePen(from: Its<Pen>, to: *mut Its<Pen>) { make(to, on(from)?.clone())?; }
    fn GdipDeletePen(at: Its<Pen>) { end(at)?; }
    fn GdipSetPenWidth(at: Its<Pen>, width: f32) { on(at)?.width = width; }
    fn GdipGetPenWidth(at: Its<Pen>, to: *mut f32) { put(to, on(at)?.width)?; }
    fn GdipSetPenUnit(at: Its<Pen>, unit: u32) { if unit > 6 || unit == 1 { return Err(INVALID) } on(at)?.unit = unit; }
    fn GdipGetPenUnit(at: Its<Pen>, to: *mut u32) { put(to, on(at)?.unit)?; }
    fn GdipSetPenLineCap197819(at: Its<Pen>, start: u32, stop: u32, between: u32) { let l = &mut on(at)?.line; (l.start, l.end) = (known(start)?, known(stop)?); l.between = dash_cap(between)?; }
    fn GdipSetPenStartCap(at: Its<Pen>, cap: u32) { on(at)?.line.start = known(cap)?; }
    fn GdipSetPenEndCap(at: Its<Pen>, cap: u32) { on(at)?.line.end = known(cap)?; }
    fn GdipSetPenDashCap197819(at: Its<Pen>, cap: u32) { on(at)?.line.between = dash_cap(cap)?; }
    fn GdipGetPenStartCap(at: Its<Pen>, to: *mut u32) { put(to, number(&on(at)?.line.start))?; }
    fn GdipGetPenEndCap(at: Its<Pen>, to: *mut u32) { put(to, number(&on(at)?.line.end))?; }
    fn GdipGetPenDashCap197819(at: Its<Pen>, to: *mut u32) { put(to, on(at)?.line.between)?; }
    fn GdipSetPenCustomStartCap(at: Its<Pen>, cap: Its<Cap>) { on(at)?.line.start = cap_of(cap)?; }
    fn GdipSetPenCustomEndCap(at: Its<Pen>, cap: Its<Cap>) { on(at)?.line.end = cap_of(cap)?; }
    fn GdipGetPenCustomStartCap(at: Its<Pen>, to: *mut Its<Cap>) { give_cap(&on(at)?.line.start, to)?; }
    fn GdipGetPenCustomEndCap(at: Its<Pen>, to: *mut Its<Cap>) { give_cap(&on(at)?.line.end, to)?; }
    fn GdipSetPenLineJoin(at: Its<Pen>, join: u32) { if join > 3 { return Err(INVALID) } on(at)?.line.join = join; }
    fn GdipGetPenLineJoin(at: Its<Pen>, to: *mut u32) { put(to, on(at)?.line.join)?; }
    fn GdipSetPenMiterLimit(at: Its<Pen>, limit: f32) { on(at)?.line.miter = f64::from(limit).max(1.); }
    fn GdipGetPenMiterLimit(at: Its<Pen>, to: *mut f32) { put(to, on(at)?.line.miter as f32)?; }
    fn GdipSetPenMode(at: Its<Pen>, align: u32) { if align > 1 { return Err(INVALID) } on(at)?.align = align; }
    fn GdipGetPenMode(at: Its<Pen>, to: *mut u32) { put(to, on(at)?.align)?; }
    fn GdipSetPenTransform(at: Its<Pen>, by: Its<Matrix>) { on(at)?.by = *on(by)?; }
    fn GdipGetPenTransform(at: Its<Pen>, to: Its<Matrix>) { *on(to)? = on(at)?.by; }
    fn GdipResetPenTransform(at: Its<Pen>) { on(at)?.by = SAME; }
    fn GdipMultiplyPenTransform(at: Its<Pen>, by: Its<Matrix>, order: u32) { follow(&mut on(at)?.by, maybe_matrix(by)?, order)?; }
    fn GdipTranslatePenTransform(at: Its<Pen>, x: f32, y: f32, order: u32) { follow(&mut on(at)?.by, Matrix::move_by(x.into(), y.into()), order)?; }
    fn GdipScalePenTransform(at: Its<Pen>, x: f32, y: f32, order: u32) { follow(&mut on(at)?.by, Matrix::scale(x.into(), y.into()), order)?; }
    fn GdipRotatePenTransform(at: Its<Pen>, angle: f32, order: u32) { follow(&mut on(at)?.by, turn(angle), order)?; }
    fn GdipSetPenColor(at: Its<Pen>, colour: u32) { on(at)?.paint = Paint::plain(colour); }
    fn GdipGetPenColor(at: Its<Pen>, to: *mut u32) { let Brush::Plain(c) = on(at)?.paint.brush else { return Err(INVALID) }; put(to, c)?; }
    fn GdipSetPenBrushFill(at: Its<Pen>, brush: Its<Paint>) { on(at)?.paint = on(brush)?.clone(); }
    fn GdipGetPenBrushFill(at: Its<Pen>, to: *mut Its<Paint>) { make(to, on(at)?.paint.clone())?; }
    fn GdipGetPenFillType(at: Its<Pen>, to: *mut u32) { put(to, match on(at)?.paint.brush { Brush::Plain(_) => 0, Brush::Hatch(..) => 1, Brush::Tiles(_) => 2, Brush::Star(_) => 3, Brush::Line(_) => 4 })?; }
    fn GdipSetPenDashStyle(at: Its<Pen>, style: u32) {
        let pen = on(at)?;
        // 5 has dashes the program says; until then it has one and none.
        if style > 5 { return Err(INVALID) }
        pen.style = style;
        if style < 5 { pen.line.dashes = pen::dashes(style); } else if pen.line.dashes.is_empty() { pen.line.dashes = [1., 1.].to_vec(); }
    }
    fn GdipGetPenDashStyle(at: Its<Pen>, to: *mut u32) { put(to, on(at)?.style)?; }
    fn GdipSetPenDashOffset(at: Its<Pen>, offset: f32) { on(at)?.line.offset = offset; }
    fn GdipGetPenDashOffset(at: Its<Pen>, to: *mut f32) { put(to, on(at)?.line.offset)?; }
    fn GdipGetPenDashCount(at: Its<Pen>, to: *mut i32) { put(to, on(at)?.line.dashes.len() as i32)?; }
    fn GdipSetPenDashArray(at: Its<Pen>, from: *const f32, count: i32) {
        let all = list(from, count)?;
        if all.is_empty() || !all.iter().all(|n| *n > 0.) { return Err(INVALID) }
        let pen = on(at)?;
        (pen.style, pen.line.dashes) = (5, all.to_vec());
    }
    fn GdipGetPenDashArray(at: Its<Pen>, to: *mut f32, count: i32) { let all = &on(at)?.line.dashes; if (count.max(0) as usize) > all.len() { return Err(INVALID) } give(&all[..count.max(0) as usize], to)?; }
    // Lines of several stripes are not drawn: a program learns so.
    fn GdipSetPenCompoundArray(at: Its<Pen>, from: *const f32, count: i32) { on(at)?; if list(from, count)? != [0., 1.] { return Err(NOT_MADE) } }
    fn GdipGetPenCompoundCount(at: Its<Pen>, to: *mut i32) { on(at)?; put(to, 0)?; }
    fn GdipGetPenCompoundArray(at: Its<Pen>, _to: *mut f32, count: i32) { on(at)?; if count != 0 { return Err(INVALID) } }
}
fn dash_cap(cap: u32) -> Result<u32, u32> {
    match cap { 0 | 2 | 3 => Ok(cap), 1 => Ok(0), _ => Err(INVALID) }
}

pub type Cap = Own;
impl Known for Own { const KIND: u32 = 0x4361_7020; }
fn arrow_of(at: Its<Cap>) -> Result<&'static mut (f32, f32, f32, bool), u32> {
    on(at)?.arrow.as_mut().ok_or(INVALID)
}
/// An arrow with one thing changed.
fn arrow(at: Its<Cap>, change: impl FnOnce(&mut (f32, f32, f32, bool))) -> Done {
    let mut new = *arrow_of(at)?;
    change(&mut new);
    let old = on(at)?;
    *old = Own { scale: old.scale, joins: old.joins, ..Own::arrow(new.0, new.1, new.2, new.3) };
    Ok(())
}
flat! {
    fn GdipCreateCustomLineCap(fill: Its<Shape>, line: Its<Shape>, base: u32, inset: f32, to: *mut Its<Cap>) {
        let one = |at: Its<Shape>| if at.is_null() { Ok(None) } else { on(at).map(|s| Some(s.path(&SAME))) };
        let (fill, line) = (one(fill)?, one(line)?);
        if fill.is_none() && line.is_none() { return Err(INVALID) }
        make(to, Own { fill, line, joins: 0, base: if base < 4 { base } else { 0 }, inset, scale: 1., arrow: None })?;
    }
    fn GdipCreateAdjustableArrowCap(height: f32, width: f32, filled: i32, to: *mut Its<Cap>) { make(to, Own::arrow(width, height, 0., filled != 0))?; }
    fn GdipCloneCustomLineCap(from: Its<Cap>, to: *mut Its<Cap>) { make(to, on(from)?.clone())?; }
    fn GdipDeleteCustomLineCap(at: Its<Cap>) { end(at)?; }
    fn GdipGetCustomLineCapType(at: Its<Cap>, to: *mut u32) { put(to, on(at)?.arrow.is_some().into())?; }
    fn GdipSetCustomLineCapStrokeCaps(at: Its<Cap>, start: u32, stop: u32) { on(at)?; if start != 0 || stop != 0 { return Err(NOT_MADE) } }
    fn GdipGetCustomLineCapStrokeCaps(at: Its<Cap>, start: *mut u32, stop: *mut u32) { on(at)?; put(start, 0)?; put(stop, 0)?; }
    fn GdipSetCustomLineCapStrokeJoin(at: Its<Cap>, join: u32) { on(at)?.joins = join; }
    fn GdipGetCustomLineCapStrokeJoin(at: Its<Cap>, to: *mut u32) { put(to, on(at)?.joins)?; }
    fn GdipSetCustomLineCapBaseCap(at: Its<Cap>, base: u32) { if base > 3 { return Err(INVALID) } on(at)?.base = base; }
    fn GdipGetCustomLineCapBaseCap(at: Its<Cap>, to: *mut u32) { put(to, on(at)?.base)?; }
    fn GdipSetCustomLineCapBaseInset(at: Its<Cap>, inset: f32) { on(at)?.inset = inset; }
    fn GdipGetCustomLineCapBaseInset(at: Its<Cap>, to: *mut f32) { put(to, on(at)?.inset)?; }
    fn GdipSetCustomLineCapWidthScale(at: Its<Cap>, scale: f32) { on(at)?.scale = scale; }
    fn GdipGetCustomLineCapWidthScale(at: Its<Cap>, to: *mut f32) { put(to, on(at)?.scale)?; }
    fn GdipSetAdjustableArrowCapHeight(at: Its<Cap>, height: f32) { arrow(at, |a| a.1 = height)?; }
    fn GdipGetAdjustableArrowCapHeight(at: Its<Cap>, to: *mut f32) { put(to, arrow_of(at)?.1)?; }
    fn GdipSetAdjustableArrowCapWidth(at: Its<Cap>, width: f32) { arrow(at, |a| a.0 = width)?; }
    fn GdipGetAdjustableArrowCapWidth(at: Its<Cap>, to: *mut f32) { put(to, arrow_of(at)?.0)?; }
    fn GdipSetAdjustableArrowCapMiddleInset(at: Its<Cap>, inset: f32) { arrow(at, |a| a.2 = inset)?; }
    fn GdipGetAdjustableArrowCapMiddleInset(at: Its<Cap>, to: *mut f32) { put(to, arrow_of(at)?.2)?; }
    fn GdipSetAdjustableArrowCapFillState(at: Its<Cap>, filled: i32) { arrow(at, |a| a.3 = filled != 0)?; }
    fn GdipGetAdjustableArrowCapFillState(at: Its<Cap>, to: *mut i32) { put(to, arrow_of(at)?.3.into())?; }
}
