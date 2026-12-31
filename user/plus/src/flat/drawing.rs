//! What draws: into a device context, a window or a picture.

use alloc::vec::Vec;

use wolfos_cocoa::paint::{Area, Mask, cover};
use wolfos_cocoa::path::Path;
use wolfos_cocoa::shape::{Matrix, Point};

use super::brushes::{Paint, Pen};
use super::pictures::{Attributes, CreateCompatibleDC, CreateDIBSection, DOTS, DeleteDC, DeleteObject, Image, info, there};
use super::shapes::{SAME, Whole, as_field, as_whole, filled, follow, from_gdi, has, maybe_matrix, spots, spots_i, touches, turn};
use super::*;
use crate::path::{Field, Shape, Spot, field, spot};
use crate::pen::End;
use crate::pixel;
use crate::brush::strong;
use crate::region::{How, Region, common, fine, hits, thin};
use crate::scale;

/// RECT
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect4 {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn SelectObject(dc: Word, object: Word) -> Word;
    fn BitBlt(dc: Word, x: i32, y: i32, width: i32, height: i32, from: Word, sx: i32, sy: i32, how: u32) -> i32;
    fn SaveDC(dc: Word) -> i32;
    fn RestoreDC(dc: Word, to: i32) -> i32;
    fn SetMapMode(dc: Word, mode: i32) -> i32;
    fn SetViewportOrgEx(dc: Word, x: i32, y: i32, old: *mut [i32; 2]) -> i32;
    fn SetWindowOrgEx(dc: Word, x: i32, y: i32, old: *mut [i32; 2]) -> i32;
    fn LPtoDP(dc: Word, points: *mut [i32; 2], count: i32) -> i32;
    fn GetClipBox(dc: Word, to: *mut Rect4) -> i32;
    fn GetDeviceCaps(dc: Word, what: i32) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetDC(window: Word) -> Word;
    fn ReleaseDC(window: Word, dc: Word) -> i32;
}
const COPY: u32 = 0xcc_0020;

/// Pixels GDI can copy from and to; made once, and larger when they must be.
struct Room {
    dc: Word,
    bitmap: Word,
    bits: *mut u32,
    width: i32,
    height: i32,
}
static mut ROOM: Room = Room { dc: 0, bitmap: 0, bits: ptr::null_mut(), width: 0, height: 0 };
fn room(width: i32, height: i32) -> Result<&'static mut Room, u32> {
    // SAFETY: only one thread is here, as `alone` says, and nobody keeps it.
    let room = unsafe { &mut *&raw mut ROOM };
    if room.width < width || room.height < height {
        let (width, height) = (width.max(room.width), height.max(room.height));
        // SAFETY: the bitmap lives as long as its bits are used.
        unsafe {
            if room.dc == 0 {
                room.dc = CreateCompatibleDC(0);
            }
            let mut bits = ptr::null_mut();
            let new = CreateDIBSection(0, &info(width as usize, height as usize), 0, &raw mut bits, 0, 0);
            if new == 0 || bits.is_null() {
                return Err(NO_MEMORY);
            }
            SelectObject(room.dc, new);
            if room.bitmap != 0 {
                DeleteObject(room.bitmap);
            }
            (room.bitmap, room.bits, room.width, room.height) = (new, bits, width, height);
        }
    }
    Ok(room)
}

#[derive(Clone, Copy)]
enum Target {
    /// A device context, and the window if it is ours to give back.
    Dc(Word, Option<Word>),
    Image(Its<Image>),
}
#[derive(Clone)]
struct State {
    by: Matrix,
    unit: u32,
    scale: f32,
    /// What a container is in.
    base: Matrix,
    /// In pixels of the target.
    clip: Region,
    smooth: u32,
    offset: u32,
    hint: u32,
    contrast: u32,
    copies: bool,
    quality: u32,
    stretch: u32,
    origin: (i32, i32),
}
pub struct Graphics {
    target: Target,
    /// How the device context was set when this was made.
    first: Matrix,
    state: State,
    saved: Vec<(u32, State)>,
    next: u32,
    pub dots: (f32, f32),
    /// A device context the program has now, with a picture's pixels as they were.
    lent: Option<(Word, Word, *mut u32, Vec<u32>)>,
}
impl Known for Graphics { const KIND: u32 = 0x4772_6170; }

/// `new` over `old`, only as much as `part` of 255.
pub fn over(new: u32, old: u32, part: u32) -> u32 {
    let new = if part == 255 { new } else { times(new, part) };
    match new >> 24 {
        255 => new,
        0 => old,
        alpha => new + times(old, 255 - alpha),
    }
}
const fn times(c: u32, by: u32) -> u32 {
    let (low, high) = ((c & 0xff_00ff) * by + 0x80_0080, (c >> 8 & 0xff_00ff) * by + 0x80_0080);
    (low + (low >> 8 & 0xff_00ff)) >> 8 & 0xff_00ff | high + (high >> 8 & 0xff_00ff) & 0xff00_ff00
}

impl Graphics {
    fn new(target: Target, first: Matrix, dots: (f32, f32)) -> Self {
        let state = State { by: SAME, unit: 1, scale: 1., base: SAME, clip: Region::All, smooth: 3, offset: 3, hint: 0, contrast: 4, copies: false, quality: 0, stretch: 3, origin: (0, 0) };
        Self { target, first, state, saved: Vec::new(), next: 1, dots, lent: None }
    }
    fn of_dc(dc: Word, window: Option<Word>) -> Result<Self, u32> {
        if dc == 0 {
            return Err(NO_MEMORY);
        }
        let mut p = [[0, 0], [1000, 0], [0, 1000]];
        // SAFETY: three points.
        let dots = unsafe {
            LPtoDP(dc, p.as_mut_ptr(), 3);
            (GetDeviceCaps(dc, 88), GetDeviceCaps(dc, 90))
        };
        let part = |a: i32, b: i32| f64::from(a - b) / 1000.;
        let first = Matrix { a: part(p[1][0], p[0][0]), b: part(p[1][1], p[0][1]), c: part(p[2][0], p[0][0]), d: part(p[2][1], p[0][1]), tx: p[0][0].into(), ty: p[0][1].into() };
        let dot = |n: i32| if n > 0 { n as f32 } else { DOTS };
        Ok(Self::new(Target::Dc(dc, window), first, (dot(dots.0), dot(dots.1))))
    }
    /// From the units of a page to pixels.
    fn page(&self) -> Matrix {
        let one = |dots: f32| f64::from(self.state.scale * match self.state.unit { 3 => dots / 72., 4 => dots, 5 => dots / 300., 6 => dots / 25.4, _ => 1. });
        Matrix::scale(one(self.dots.0), one(self.dots.1))
    }
    /// From the world to pixels.
    pub fn device(&self) -> Matrix {
        self.state.by.then(&self.page()).then(&self.state.base).then(&self.first)
    }
    fn smooth(&self) -> bool {
        matches!(self.state.smooth, 2 | 4 | 5)
    }
    /// Where the middle of a pixel is.
    fn shift(&self) -> Matrix {
        if matches!(self.state.offset, 2 | 4) { SAME } else { Matrix::move_by(0.5, 0.5) }
    }
    /// How texts are drawn, one of `TextRenderingHint`.
    pub fn hint(&self) -> u32 {
        self.state.hint
    }
    /// How many pixels a unit of its page has.
    pub fn page_scale(&self) -> f32 {
        self.page().d as f32
    }
    /// Draw only in a rectangle of the world from now on; what there was before.
    pub fn clip_to(&mut self, r: Field) -> Region {
        let kept = self.state.clip.clone();
        self.state.clip = kept.clone().with(Region::Rect(positive(r)).turned(&self.device()), How::Both);
        kept
    }
    pub fn clip_back(&mut self, kept: Region) {
        self.state.clip = kept;
    }
    /// Letters as pixels, and as outlines that `by` brings into pixels.
    pub fn letters(&mut self, mask: &Mask, paint: &Paint) -> Done {
        self.brushed(mask, paint, &self.device())
    }
    pub fn outlines(&mut self, shape: &Shape, paint: &Paint, by: &Matrix) -> Done {
        let area = self.area()?;
        let path = shape.path(by);
        let mask = if matches!(self.state.hint, 1 | 2) { hits(&path, false, within(&path, area)) } else { cover(&path, false, area) };
        self.brushed(&mask, paint, &self.device())
    }
    /// Which pixels there are to draw on at all.
    fn area(&self) -> Result<Area, u32> {
        let all = match self.target {
            Target::Image(image) => {
                let image = on(image)?;
                Area::new(0, 0, image.width as i32, image.height as i32)
            }
            Target::Dc(dc, _) => {
                let mut r = Rect4::default();
                plainly(dc, || {
                    // SAFETY: a rectangle of ours.
                    unsafe { GetClipBox(dc, &raw mut r) };
                });
                Area::new(r.left, r.top, r.right, r.bottom)
            }
        };
        let [x, y, w, h] = as_whole(self.state.clip.bounds());
        Ok(all.common(&Area::new(x, y, x.saturating_add(w), y.saturating_add(h))))
    }
    /// Let `f` change the pixels of an area, row after row. Without `reads` it
    /// sets all of them.
    fn change(&mut self, area: Area, reads: bool, mut f: impl FnMut(i32, &mut [u32])) -> Done {
        if self.lent.is_some() {
            return Err(BUSY);
        }
        if area.is_empty() {
            return Ok(());
        }
        let (width, height) = (area.width(), area.height());
        match self.target {
            Target::Image(image) => {
                let image = on(image)?;
                let mut row = Vec::with_capacity(width);
                for y in area.top..area.bottom {
                    row.clear();
                    if reads {
                        image.strong_row(y as usize, area.left as usize, width, &mut row);
                    } else {
                        row.resize(width, 0);
                    }
                    f(y, &mut row);
                    image.set_strong_row(y as usize, area.left as usize, &row);
                }
            }
            Target::Dc(dc, _) => {
                let room = room(width as i32, height as i32)?;
                // SAFETY: the room is at least as large as the area.
                unsafe {
                    plainly(dc, || {
                        if reads {
                            BitBlt(room.dc, 0, 0, width as i32, height as i32, dc, area.left, area.top, COPY);
                        }
                        for y in 0..height {
                            f(area.top + y as i32, core::slice::from_raw_parts_mut(room.bits.add(y * room.width as usize), width));
                        }
                        BitBlt(dc, area.left, area.top, width as i32, height as i32, room.dc, 0, 0, COPY);
                    });
                }
            }
        }
        Ok(())
    }
    /// Colours, as strong as they are opaque, where a mask lets them.
    pub fn paint(&mut self, mask: &Mask, mut colour: impl FnMut(i32, i32) -> u32) -> Done {
        let area = mask.area.common(&self.area()?);
        if area.is_empty() {
            return Ok(());
        }
        let clip = self.state.clip.mask(&SAME, area);
        let copies = self.state.copies;
        self.change(area, true, |y, row| {
            let from = (y - mask.area.top) as usize * mask.area.width() + (area.left - mask.area.left) as usize;
            for ((x, to), &part) in (area.left..).zip(row).zip(&mask.covers[from..]) {
                if part == 0 || clip.as_ref().is_some_and(|c| c.at(x, y) == 0) {
                    continue;
                }
                let new = colour(x, y);
                *to = if copies { times(new, part.into()) + if part == 255 { 0 } else { times(*to, 255 - u32::from(part)) } } else { over(new, *to, part.into()) };
            }
        })
    }
    fn brushed(&mut self, mask: &Mask, paint: &Paint, by: &Matrix) -> Done {
        if let crate::brush::Brush::Plain(c) = paint.brush {
            let c = strong(c);
            return self.paint(mask, |_, _| c);
        }
        let back = paint.by.then(by).back().unwrap_or(SAME);
        let origin = self.state.origin;
        self.paint(mask, |x, y| if matches!(paint.brush, crate::brush::Brush::Hatch(..)) { paint.brush.at(x - origin.0, y - origin.1, &back) } else { paint.brush.at(x, y, &back) })
    }
    fn mask(&self, path: &Path, odd: bool, area: Area) -> Mask {
        if self.smooth() { cover(path, odd, area) } else { hits(path, odd, within(path, area)) }
    }
    pub fn fill(&mut self, shape: &Shape, paint: &Paint) -> Done {
        let by = self.device().then(&self.shift());
        let area = self.area()?;
        let mask = self.mask(&shape.path(&by), !shape.winding, area);
        self.brushed(&mask, paint, &by)
    }
    pub fn stroke(&mut self, shape: &Shape, pen: &Pen) -> Done {
        let (device, shift) = (self.device(), self.shift());
        let area = self.area()?;
        // How wide it is in pixels, and in the units it goes along in.
        let dots = f64::from(self.dots.0);
        let world = pen.unit == 0;
        let width = f64::from(pen.width) * match pen.unit { 0 => device.by(), 3 => dots / 72., 4 => dots, 5 => dots / 300., 6 => dots / 25.4, _ => 1. };
        let path = shape.path(&device);
        let inside = pen.align == 1 && width > 1.5 && !shape.points.is_empty();
        let simple = [&pen.line.start, &pen.line.end].iter().all(|c| matches!(c, End::Known(0..=3)));
        let mask = if width <= 1.01 && !self.smooth() && simple {
            let path = if pen.line.dashes.is_empty() { path.clone() } else {
                let lengths: Vec<f64> = pen.line.dashes.iter().map(|n| f64::from(*n)).collect();
                path.dashed(pen.line.offset.into(), &lengths, 0.1)
            };
            // A line through whole points goes through those pixels.
            thin(&path.moved(&shift), area)
        } else {
            let wide = if world && width > 1. {
                let fine = 0.05 / device.by().max(1e-6);
                let width = f64::from(pen.width) * if inside { 2. } else { 1. };
                pen.wide(&shape.path(&SAME), width, fine).moved(&device)
            } else {
                pen.wide(&path, width.max(1.) * if inside { 2. } else { 1. }, 0.05)
            };
            let mask = self.mask(&wide.moved(&shift), false, area);
            if inside { mask.and(&self.mask(&path.moved(&shift), !shape.winding, area)) } else { mask }
        };
        self.brushed(&mask, &pen.paint, &device.then(&shift))
    }
    /// A part of a picture into three corners.
    fn picture(&mut self, image: &Image, to: [Spot; 3], from: Field, attributes: Its<Attributes>) -> Done {
        let (from, whole) = (positive(from), from);
        if from.width == 0. || from.height == 0. {
            return Ok(());
        }
        let Some(part) = there(image, from) else { return Ok(()) };
        let [a, b, c] = to.map(Spot::fine);
        let across = Matrix { a: b.x - a.x, b: b.y - a.y, c: c.x - a.x, d: c.y - a.y, tx: a.x, ty: a.y };
        // A negative width counts from the other side.
        let unit = Matrix { a: whole.width.into(), d: whole.height.into(), tx: whole.x.into(), ty: whole.y.into(), ..SAME };
        let Some(unit) = unit.back() else { return Ok(()) };
        let by = unit.then(&across).then(&self.device());
        let Some(back) = by.back() else { return Ok(()) };
        let mut outline = Path::default();
        outline.rect(fine(part));
        let outline = outline.moved(&by);
        let mask = hits(&outline, false, within(&outline, self.area()?));
        let area = mask.area;
        if area.is_empty() {
            return Ok(());
        }
        // Only what is looked at.
        let how = scale::How::of(self.state.stretch);
        let seen = back.of_rect(wolfos_cocoa::shape::Rect::new(area.left.into(), area.top.into(), area.width() as f64, area.height() as f64));
        let more = 2. * back.by().max(back.a.abs()).max(back.d.abs()).max(1.) + 1.;
        let low = |n: f64, least: f32, most: f32| libm::floor(n).clamp(libm::floorf(least).into(), libm::ceilf(most).into()) as usize;
        let (left, right) = (low(seen.at.x - more, part.x, part.x + part.width), low(seen.right() + more + 1., part.x, part.x + part.width));
        let (top, bottom) = (low(seen.at.y - more, part.y, part.y + part.height), low(seen.top() + more + 1., part.y, part.y + part.height));
        if left >= right || top >= bottom {
            return Ok(());
        }
        let width = right - left;
        let effect = if attributes.is_null() { None } else { Some(on(attributes)?.of(1)).filter(|e| !e.is_none()) };
        let mut pixels = Vec::with_capacity(width * (bottom - top));
        for y in top..bottom {
            match effect {
                Some(e) => pixels.extend((left..right).map(|x| strong(e.of(image.pixel(x, y))))),
                None => image.strong_row(y, left, width, &mut pixels),
            }
        }
        let from = scale::Picture { pixels: &pixels, width, part: [0, 0, width, bottom - top] };
        let back = back.then(&Matrix::move_by(-(left as f64), -(top as f64)));
        let middle = |x: i32, y: i32| back.of(Point { x: f64::from(x) + 0.5, y: f64::from(y) + 0.5 });
        if back.b.abs() < 1e-9 && back.c.abs() < 1e-9 {
            let all = scale::upright(from, (area.width(), area.height()), middle(area.left, area.top), Point { x: back.a, y: back.d }, how);
            let width = area.width();
            return self.paint(&mask, |x, y| all[(y - area.top) as usize * width + (x - area.left) as usize]);
        }
        self.paint(&mask, |x, y| scale::turned(from, middle(x, y), &back, how))
    }
    /// How large a picture is drawn that has dots of its own.
    fn natural(&self, image: &Image) -> (f32, f32) {
        // As many inches as it says it has.
        let page = self.page();
        (image.width as f32 / image.dots.0 * self.dots.0 / page.a as f32, image.height as f32 / image.dots.1 * self.dots.1 / page.d as f32)
    }
    fn clip(&mut self, new: Region, how: u32) -> Done {
        let how = How::of(how).ok_or(INVALID)?;
        let new = new.turned(&self.device());
        self.state.clip = core::mem::take(&mut self.state.clip).with(new, how);
        Ok(())
    }
    /// An area of pixels in units of the world.
    fn seen(&self, pixels: &Region) -> Region {
        pixels.turned(&self.device().back().unwrap_or(SAME))
    }
    fn visible(&self) -> Result<Region, u32> {
        let a = self.area()?;
        Ok(Region::Rect(as_field([a.left, a.top, a.right - a.left, a.bottom - a.top])).with(self.state.clip.clone(), How::Both))
    }
    fn save(&mut self) -> u32 {
        let n = self.next;
        self.next += 1;
        self.saved.push((n, self.state.clone()));
        n
    }
    fn space(&self, n: u32) -> Result<Matrix, u32> {
        // From one of the spaces to pixels: world, page, pixels.
        match n {
            0 => Ok(self.device()),
            1 => Ok(self.page().then(&self.state.base).then(&self.first)),
            2 => Ok(SAME),
            _ => Err(INVALID),
        }
    }
}
/// With a device context's own pixels, and as it was afterwards.
fn plainly(dc: Word, f: impl FnOnce()) {
    // SAFETY: the program's; it is put back.
    unsafe {
        let old = SaveDC(dc);
        SetMapMode(dc, 1);
        SetViewportOrgEx(dc, 0, 0, ptr::null_mut());
        SetWindowOrgEx(dc, 0, 0, ptr::null_mut());
        f();
        RestoreDC(dc, old);
    }
}
fn within(path: &Path, area: Area) -> Area {
    let Some(b) = path.bounds() else { return Area { right: area.left, bottom: area.top, ..area } };
    let limit = |n: f64| n.clamp(-1e8, 1e8) as i32;
    area.common(&Area::new(limit(b.at.x) - 1, limit(b.at.y) - 1, limit(b.right()) + 2, limit(b.top()) + 2))
}
fn positive(r: Field) -> Field {
    field(r.x + r.width.min(0.), r.y + r.height.min(0.), r.width.abs(), r.height.abs())
}
fn corners(r: Field) -> [Spot; 3] {
    [spot(r.x, r.y), spot(r.x + r.width, r.y), spot(r.x, r.y + r.height)]
}
/// The units a part of a picture is given in, as its pixels.
fn in_pixels(image: &Image, r: Field, unit: u32) -> Result<Field, u32> {
    let by = |dots: f32| Ok(match unit { 2 => 1., 3 => dots / 72., 4 => dots, 5 => dots / 300., 6 => dots / 25.4, _ => return Err(INVALID) });
    let (x, y) = (by(image.dots.0)?, by(image.dots.1)?);
    Ok(field(r.x * x, r.y * y, r.width * x, r.height * y))
}

flat! {
    fn GdipCreateFromHDC(dc: Word, to: *mut Its<Graphics>) { make(to, Graphics::of_dc(dc, None)?)?; }
    fn GdipCreateFromHDC2(dc: Word, _device: Word, to: *mut Its<Graphics>) { make(to, Graphics::of_dc(dc, None)?)?; }
    // Given back when it is deleted.
    fn GdipCreateFromHWND(window: Word, to: *mut Its<Graphics>) { let dc = unsafe { GetDC(window) }; make(to, Graphics::of_dc(dc, Some(window))?)?; }
    fn GdipCreateFromHWNDICM(window: Word, to: *mut Its<Graphics>) { let dc = unsafe { GetDC(window) }; make(to, Graphics::of_dc(dc, Some(window))?)?; }
    fn GdipGetImageGraphicsContext(image: Its<Image>, to: *mut Its<Graphics>) {
        let one = on(image)?;
        if pixel::indexed(one.format) { return Err(NO_MEMORY) }
        make(to, Graphics::new(Target::Image(image), SAME, one.dots))?;
    }
    fn GdipDeleteGraphics(at: Its<Graphics>) {
        let g = on(at)?;
        give_back(g)?;
        if let Target::Dc(dc, Some(window)) = g.target {
            // SAFETY: from `GetDC`.
            unsafe { ReleaseDC(window, dc) };
        }
        end(at)?;
    }
    fn GdipFlush(at: Its<Graphics>, _how: u32) { on(at)?; }
    fn GdipGetDC(at: Its<Graphics>, to: *mut Word) {
        let g = on(at)?;
        if g.lent.is_some() { return Err(BUSY) }
        match g.target {
            Target::Dc(dc, _) => { g.lent = Some((0, 0, ptr::null_mut(), Vec::new())); put(to, dc)?; }
            Target::Image(image) => {
                let image = on(image)?;
                let all = image.all();
                let mut bits = ptr::null_mut();
                // SAFETY: the bitmap has as many pixels as the picture.
                unsafe {
                    let dc = CreateCompatibleDC(0);
                    let bitmap = CreateDIBSection(0, &info(image.width, image.height), 0, &raw mut bits, 0, 0);
                    if bitmap == 0 || bits.is_null() { return Err(NO_MEMORY) }
                    ptr::copy_nonoverlapping(all.as_ptr(), bits, all.len());
                    SelectObject(dc, bitmap);
                    g.lent = Some((dc, bitmap, bits, all));
                    put(to, dc)?;
                }
            }
        }
    }
    fn GdipReleaseDC(at: Its<Graphics>, _dc: Word) { let g = on(at)?; if g.lent.is_none() { return Err(INVALID) } give_back(g)?; }

    fn GdipSaveGraphics(at: Its<Graphics>, to: *mut u32) { let n = on(at)?.save(); put(to, n)?; }
    fn GdipRestoreGraphics(at: Its<Graphics>, n: u32) { restore(on(at)?, n)?; }
    fn GdipBeginContainer2(at: Its<Graphics>, to: *mut u32) { let g = on(at)?; let n = g.save(); contain(g, SAME); put(to, n)?; }
    fn GdipBeginContainer(at: Its<Graphics>, place: *const Field, from: *const Field, unit: u32, to: *mut u32) {
        let g = on(at)?;
        let by = into(g, get(place)?, get(from)?, unit)?;
        let n = g.save();
        contain(g, by);
        put(to, n)?;
    }
    fn GdipBeginContainerI(at: Its<Graphics>, place: *const Whole, from: *const Whole, unit: u32, to: *mut u32) {
        let g = on(at)?;
        let by = into(g, as_field(get(place)?), as_field(get(from)?), unit)?;
        let n = g.save();
        contain(g, by);
        put(to, n)?;
    }
    fn GdipEndContainer(at: Its<Graphics>, n: u32) { restore(on(at)?, n)?; }

    fn GdipSetWorldTransform(at: Its<Graphics>, by: Its<Matrix>) { let by = *on(by)?; if by.back().is_none() { return Err(INVALID) } on(at)?.state.by = by; }
    fn GdipGetWorldTransform(at: Its<Graphics>, to: Its<Matrix>) { *on(to)? = on(at)?.state.by; }
    fn GdipResetWorldTransform(at: Its<Graphics>) { on(at)?.state.by = SAME; }
    fn GdipMultiplyWorldTransform(at: Its<Graphics>, by: Its<Matrix>, order: u32) { follow(&mut on(at)?.state.by, maybe_matrix(by)?, order)?; }
    fn GdipTranslateWorldTransform(at: Its<Graphics>, x: f32, y: f32, order: u32) { follow(&mut on(at)?.state.by, Matrix::move_by(x.into(), y.into()), order)?; }
    fn GdipScaleWorldTransform(at: Its<Graphics>, x: f32, y: f32, order: u32) { if x == 0. || y == 0. { return Err(INVALID) } follow(&mut on(at)?.state.by, Matrix::scale(x.into(), y.into()), order)?; }
    fn GdipRotateWorldTransform(at: Its<Graphics>, angle: f32, order: u32) { follow(&mut on(at)?.state.by, turn(angle), order)?; }
    fn GdipSetPageUnit(at: Its<Graphics>, unit: u32) { if unit == 0 || unit > 6 { return Err(INVALID) } on(at)?.state.unit = unit; }
    fn GdipGetPageUnit(at: Its<Graphics>, to: *mut u32) { put(to, on(at)?.state.unit)?; }
    fn GdipSetPageScale(at: Its<Graphics>, scale: f32) { if !(scale > 0.) { return Err(INVALID) } on(at)?.state.scale = scale; }
    fn GdipGetPageScale(at: Its<Graphics>, to: *mut f32) { put(to, on(at)?.state.scale)?; }
    fn GdipResetPageTransform(at: Its<Graphics>) { let s = &mut on(at)?.state; (s.unit, s.scale) = (1, 1.); }
    fn GdipGetDpiX(at: Its<Graphics>, to: *mut f32) { put(to, on(at)?.dots.0)?; }
    fn GdipGetDpiY(at: Its<Graphics>, to: *mut f32) { put(to, on(at)?.dots.1)?; }
    fn GdipTransformPoints(at: Its<Graphics>, to: u32, from: u32, points: *mut Spot, count: i32) { let g = on(at)?; let by = g.space(from)?.then(&g.space(to)?.back().ok_or(INVALID)?); let new: Vec<Spot> = spots(points, count)?.iter().map(|p| Spot::of(by.of(p.fine()))).collect(); give(&new, points)?; }
    fn GdipTransformPointsI(at: Its<Graphics>, to: u32, from: u32, points: *mut [i32; 2], count: i32) { let g = on(at)?; let by = g.space(from)?.then(&g.space(to)?.back().ok_or(INVALID)?); let new: Vec<[i32; 2]> = spots_i(points, count)?.iter().map(|p| by.of(p.fine())).map(|p| [p.x, p.y].map(|n| libm::floor(n + 0.5) as i32)).collect(); give(&new, points)?; }

    fn GdipSetSmoothingMode(at: Its<Graphics>, mode: u32) { if mode > 5 { return Err(INVALID) } on(at)?.state.smooth = if mode < 2 { 3 } else if mode == 2 { 4 } else { mode }; }
    fn GdipGetSmoothingMode(at: Its<Graphics>, to: *mut u32) { put(to, on(at)?.state.smooth)?; }
    fn GdipSetPixelOffsetMode(at: Its<Graphics>, mode: u32) { if mode > 4 { return Err(INVALID) } on(at)?.state.offset = mode; }
    fn GdipGetPixelOffsetMode(at: Its<Graphics>, to: *mut u32) { put(to, on(at)?.state.offset)?; }
    fn GdipSetTextRenderingHint(at: Its<Graphics>, hint: u32) { if hint > 5 { return Err(INVALID) } on(at)?.state.hint = hint; }
    fn GdipGetTextRenderingHint(at: Its<Graphics>, to: *mut u32) { put(to, on(at)?.state.hint)?; }
    fn GdipSetTextContrast(at: Its<Graphics>, contrast: u32) { if contrast > 12 { return Err(INVALID) } on(at)?.state.contrast = contrast; }
    fn GdipGetTextContrast(at: Its<Graphics>, to: *mut u32) { put(to, on(at)?.state.contrast)?; }
    fn GdipSetCompositingMode(at: Its<Graphics>, mode: u32) { if mode > 1 { return Err(INVALID) } on(at)?.state.copies = mode == 1; }
    fn GdipGetCompositingMode(at: Its<Graphics>, to: *mut u32) { put(to, on(at)?.state.copies.into())?; }
    fn GdipSetCompositingQuality(at: Its<Graphics>, quality: u32) { if quality > 4 { return Err(INVALID) } on(at)?.state.quality = quality; }
    fn GdipGetCompositingQuality(at: Its<Graphics>, to: *mut u32) { put(to, on(at)?.state.quality)?; }
    fn GdipSetInterpolationMode(at: Its<Graphics>, mode: u32) { if mode > 7 { return Err(INVALID) } on(at)?.state.stretch = match mode { 0 | 1 => 3, 2 => 7, n => n }; }
    fn GdipGetInterpolationMode(at: Its<Graphics>, to: *mut u32) { put(to, on(at)?.state.stretch)?; }
    fn GdipSetRenderingOrigin(at: Its<Graphics>, x: i32, y: i32) { on(at)?.state.origin = (x, y); }
    fn GdipGetRenderingOrigin(at: Its<Graphics>, x: *mut i32, y: *mut i32) { let o = on(at)?.state.origin; put(x, o.0)?; put(y, o.1)?; }
    fn GdipGetNearestColor(at: Its<Graphics>, colour: *mut u32) { on(at)?; get(colour)?; }

    fn GdipSetClipGraphics(at: Its<Graphics>, other: Its<Graphics>, how: u32) { let o = on(other)?; let r = o.seen(&o.state.clip); on(at)?.clip(r, how)?; }
    fn GdipSetClipRect(at: Its<Graphics>, x: f32, y: f32, w: f32, h: f32, how: u32) { on(at)?.clip(Region::Rect(positive(field(x, y, w, h))), how)?; }
    fn GdipSetClipRectI(at: Its<Graphics>, x: i32, y: i32, w: i32, h: i32, how: u32) { on(at)?.clip(Region::Rect(positive(as_field([x, y, w, h]))), how)?; }
    fn GdipSetClipPath(at: Its<Graphics>, path: Its<Shape>, how: u32) { let r = filled(on(path)?); on(at)?.clip(r, how)?; }
    fn GdipSetClipRegion(at: Its<Graphics>, region: Its<Region>, how: u32) { let r = on(region)?.clone(); on(at)?.clip(r, how)?; }
    fn GdipSetClipHrgn(at: Its<Graphics>, region: Word, how: u32) {
        // Its numbers are pixels already.
        let (g, how, new) = (on(at)?, How::of(how).ok_or(INVALID)?, from_gdi(region)?);
        g.state.clip = core::mem::take(&mut g.state.clip).with(new, how);
    }
    fn GdipResetClip(at: Its<Graphics>) { on(at)?.state.clip = Region::All; }
    fn GdipTranslateClip(at: Its<Graphics>, x: f32, y: f32) { moved(on(at)?, x, y); }
    fn GdipTranslateClipI(at: Its<Graphics>, x: i32, y: i32) { moved(on(at)?, x as f32, y as f32); }
    fn GdipGetClip(at: Its<Graphics>, to: Its<Region>) { let g = on(at)?; *on(to)? = g.seen(&g.state.clip); }
    fn GdipGetClipBounds(at: Its<Graphics>, to: *mut Field) { let g = on(at)?; put(to, g.seen(&g.state.clip).bounds())?; }
    fn GdipGetClipBoundsI(at: Its<Graphics>, to: *mut Whole) { let g = on(at)?; put(to, as_whole(g.seen(&g.state.clip).bounds()))?; }
    fn GdipIsClipEmpty(at: Its<Graphics>, to: *mut i32) { let c = &on(at)?.state.clip; put(to, (*c != Region::All && c.rects(&SAME).is_empty()).into())?; }
    fn GdipGetVisibleClipBounds(at: Its<Graphics>, to: *mut Field) { let g = on(at)?; put(to, g.seen(&Region::Rect(g.visible()?.bounds())).bounds())?; }
    fn GdipGetVisibleClipBoundsI(at: Its<Graphics>, to: *mut Whole) { let g = on(at)?; put(to, as_whole(g.seen(&Region::Rect(g.visible()?.bounds())).bounds()))?; }
    fn GdipIsVisibleClipEmpty(at: Its<Graphics>, to: *mut i32) { let g = on(at)?; put(to, (g.area()?.is_empty() || g.visible()?.rects(&SAME).is_empty()).into())?; }
    fn GdipIsVisiblePoint(at: Its<Graphics>, x: f32, y: f32, to: *mut i32) { put(to, sees(on(at)?, x, y)?.into())?; }
    fn GdipIsVisiblePointI(at: Its<Graphics>, x: i32, y: i32, to: *mut i32) { put(to, sees(on(at)?, x as f32, y as f32)?.into())?; }
    fn GdipIsVisibleRect(at: Its<Graphics>, x: f32, y: f32, w: f32, h: f32, to: *mut i32) { put(to, sees_any(on(at)?, field(x, y, w, h))?.into())?; }
    fn GdipIsVisibleRectI(at: Its<Graphics>, x: i32, y: i32, w: i32, h: i32, to: *mut i32) { put(to, sees_any(on(at)?, as_field([x, y, w, h]))?.into())?; }

    fn GdipGraphicsClear(at: Its<Graphics>, colour: u32) {
        let g = on(at)?;
        let (area, new) = (g.area()?, strong(colour));
        let clip = g.state.clip.mask(&SAME, area);
        g.change(area, clip.is_some(), |y, row| match &clip {
            None => row.fill(new),
            Some(clip) => row.iter_mut().zip(area.left..).filter(|(_, x)| clip.at(*x, y) != 0).for_each(|(to, _)| *to = new),
        })?;
    }
}
fn give_back(g: &mut Graphics) -> Done {
    let Some((dc, bitmap, bits, old)) = g.lent.take() else { return Ok(()) };
    let Target::Image(image) = g.target else { return Ok(()) };
    let image = on(image)?;
    for (n, was) in old.iter().enumerate() {
        // SAFETY: as many pixels as there were.
        let now = unsafe { *bits.add(n) };
        // What GDI changed is opaque.
        if now & 0xff_ffff != was & 0xff_ffff {
            image.set(n % image.width, n / image.width, now | 0xff00_0000);
        }
    }
    // SAFETY: made by `GdipGetDC`.
    unsafe {
        DeleteDC(dc);
        DeleteObject(bitmap);
    }
    Ok(())
}
fn restore(g: &mut Graphics, n: u32) -> Done {
    if let Some(at) = g.saved.iter().position(|s| s.0 == n) {
        g.state = g.saved[at].1.clone();
        g.saved.truncate(at);
    }
    Ok(())
}
/// All that is there stays as it is for what is in a container.
fn contain(g: &mut Graphics, by: Matrix) {
    let back = g.first.back().unwrap_or(SAME);
    let base = by.then(&g.device()).then(&back);
    let clip = core::mem::take(&mut g.state.clip);
    g.state = State { base, clip, ..Graphics::new(g.target, SAME, g.dots).state };
}
fn into(g: &Graphics, to: Field, from: Field, unit: u32) -> Result<Matrix, u32> {
    if !(from.width > 0. && from.height > 0.) || unit < 2 {
        return Err(INVALID);
    }
    let dots = g.dots.0;
    let by = f64::from(match unit { 3 => dots / 72., 4 => dots, 5 => dots / 300., 6 => dots / 25.4, _ => 1. });
    // A unit of the container's page is a pixel before this.
    let (x, y) = (f64::from(to.width / from.width) / by, f64::from(to.height / from.height) / by);
    Ok(Matrix { a: x, d: y, tx: f64::from(to.x) - f64::from(from.x) * by * x, ty: f64::from(to.y) - f64::from(from.y) * by * y, ..SAME })
}
fn moved(g: &mut Graphics, x: f32, y: f32) {
    let by = g.device();
    let (x, y) = (f64::from(x), f64::from(y));
    g.state.clip = g.state.clip.turned(&Matrix::move_by(by.a * x + by.c * y, by.b * x + by.d * y));
}
fn sees(g: &Graphics, x: f32, y: f32) -> Result<bool, u32> {
    let p = Spot::of(g.device().of(spot(x, y).fine()));
    Ok(has(&g.visible()?, p.x, p.y))
}
fn sees_any(g: &Graphics, r: Field) -> Result<bool, u32> {
    let there = g.visible()?;
    Ok(match Region::Rect(r).turned(&g.device()) {
        Region::Rect(r) => touches(&there, r) && common(r, there.bounds()).is_some(),
        other => !there.with(other, How::Both).rects(&SAME).is_empty(),
    })
}

/// A figure, made by one of its functions and then drawn or filled.
fn shape(f: impl FnOnce(&mut Shape)) -> Shape {
    let mut shape = Shape { winding: true, ..Shape::default() };
    f(&mut shape);
    shape
}
fn draw(at: Its<Graphics>, pen: Its<Pen>, f: impl FnOnce(&mut Shape)) -> Done {
    let (g, pen) = (on(at)?, on(pen)?);
    g.stroke(&shape(f), pen)
}
fn fill(at: Its<Graphics>, brush: Its<Paint>, f: impl FnOnce(&mut Shape)) -> Done {
    let (g, brush) = (on(at)?, on(brush)?);
    g.fill(&shape(f), brush)
}
/// Lines and curves need a number of points; without it nothing is drawn.
fn need(count: i32, least: i32) -> Done {
    if count < least { Err(INVALID) } else { Ok(()) }
}
fn f4(x: i32, y: i32, w: i32, h: i32) -> Field {
    as_field([x, y, w, h])
}
fn s2(x: i32, y: i32) -> Spot {
    spot(x as f32, y as f32)
}
fn some(r: Field) -> bool {
    r.width > 0. && r.height > 0.
}
flat! {
    fn GdipDrawLine(at: Its<Graphics>, pen: Its<Pen>, x: f32, y: f32, x2: f32, y2: f32) { draw(at, pen, |s| s.lines(&[spot(x, y), spot(x2, y2)]))?; }
    fn GdipDrawLineI(at: Its<Graphics>, pen: Its<Pen>, x: i32, y: i32, x2: i32, y2: i32) { draw(at, pen, |s| s.lines(&[s2(x, y), s2(x2, y2)]))?; }
    fn GdipDrawLines(at: Its<Graphics>, pen: Its<Pen>, points: *const Spot, count: i32) { need(count, 2)?; let p = spots(points, count)?; draw(at, pen, |s| s.lines(&p))?; }
    fn GdipDrawLinesI(at: Its<Graphics>, pen: Its<Pen>, points: *const [i32; 2], count: i32) { need(count, 2)?; let p = spots_i(points, count)?; draw(at, pen, |s| s.lines(&p))?; }
    fn GdipDrawArc(at: Its<Graphics>, pen: Its<Pen>, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) { draw(at, pen, |s| s.arc(field(x, y, w, h), start, sweep))?; }
    fn GdipDrawArcI(at: Its<Graphics>, pen: Its<Pen>, x: i32, y: i32, w: i32, h: i32, start: f32, sweep: f32) { draw(at, pen, |s| s.arc(f4(x, y, w, h), start, sweep))?; }
    fn GdipDrawBezier(at: Its<Graphics>, pen: Its<Pen>, x: f32, y: f32, x2: f32, y2: f32, x3: f32, y3: f32, x4: f32, y4: f32) { draw(at, pen, |s| { s.curves(&[spot(x, y), spot(x2, y2), spot(x3, y3), spot(x4, y4)]); })?; }
    fn GdipDrawBezierI(at: Its<Graphics>, pen: Its<Pen>, x: i32, y: i32, x2: i32, y2: i32, x3: i32, y3: i32, x4: i32, y4: i32) { draw(at, pen, |s| { s.curves(&[s2(x, y), s2(x2, y2), s2(x3, y3), s2(x4, y4)]); })?; }
    fn GdipDrawBeziers(at: Its<Graphics>, pen: Its<Pen>, points: *const Spot, count: i32) { let p = spots(points, count)?; if p.len() % 3 != 1 { return Err(INVALID) } draw(at, pen, |s| { s.curves(&p); })?; }
    fn GdipDrawBeziersI(at: Its<Graphics>, pen: Its<Pen>, points: *const [i32; 2], count: i32) { let p = spots_i(points, count)?; if p.len() % 3 != 1 { return Err(INVALID) } draw(at, pen, |s| { s.curves(&p); })?; }
    fn GdipDrawRectangle(at: Its<Graphics>, pen: Its<Pen>, x: f32, y: f32, w: f32, h: f32) { if w < 0. || h < 0. { return Ok(()) } draw(at, pen, |s| s.rect(field(x, y, w, h)))?; }
    fn GdipDrawRectangleI(at: Its<Graphics>, pen: Its<Pen>, x: i32, y: i32, w: i32, h: i32) { if w < 0 || h < 0 { return Ok(()) } draw(at, pen, |s| s.rect(f4(x, y, w, h)))?; }
    fn GdipDrawRectangles(at: Its<Graphics>, pen: Its<Pen>, from: *const Field, count: i32) { need(count, 1)?; let all = list(from, count)?; draw(at, pen, |s| all.iter().for_each(|r| s.rect(*r)))?; }
    fn GdipDrawRectanglesI(at: Its<Graphics>, pen: Its<Pen>, from: *const Whole, count: i32) { need(count, 1)?; let all = list(from, count)?; draw(at, pen, |s| all.iter().for_each(|r| s.rect(as_field(*r))))?; }
    fn GdipDrawEllipse(at: Its<Graphics>, pen: Its<Pen>, x: f32, y: f32, w: f32, h: f32) { draw(at, pen, |s| s.oval(field(x, y, w, h)))?; }
    fn GdipDrawEllipseI(at: Its<Graphics>, pen: Its<Pen>, x: i32, y: i32, w: i32, h: i32) { draw(at, pen, |s| s.oval(f4(x, y, w, h)))?; }
    fn GdipDrawPie(at: Its<Graphics>, pen: Its<Pen>, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) { draw(at, pen, |s| s.pie(field(x, y, w, h), start, sweep))?; }
    fn GdipDrawPieI(at: Its<Graphics>, pen: Its<Pen>, x: i32, y: i32, w: i32, h: i32, start: f32, sweep: f32) { draw(at, pen, |s| s.pie(f4(x, y, w, h), start, sweep))?; }
    fn GdipDrawPolygon(at: Its<Graphics>, pen: Its<Pen>, points: *const Spot, count: i32) { need(count, 2)?; let p = spots(points, count)?; draw(at, pen, |s| s.polygon(&p))?; }
    fn GdipDrawPolygonI(at: Its<Graphics>, pen: Its<Pen>, points: *const [i32; 2], count: i32) { need(count, 2)?; let p = spots_i(points, count)?; draw(at, pen, |s| s.polygon(&p))?; }
    fn GdipDrawPath(at: Its<Graphics>, pen: Its<Pen>, path: Its<Shape>) { let path = on(path)?; on(at)?.stroke(path, on(pen)?)?; }
    fn GdipDrawCurve(at: Its<Graphics>, pen: Its<Pen>, points: *const Spot, count: i32) { curve(at, pen, spots(points, count)?, 0.5, false, 0, count - 1)?; }
    fn GdipDrawCurveI(at: Its<Graphics>, pen: Its<Pen>, points: *const [i32; 2], count: i32) { curve(at, pen, spots_i(points, count)?, 0.5, false, 0, count - 1)?; }
    fn GdipDrawCurve2(at: Its<Graphics>, pen: Its<Pen>, points: *const Spot, count: i32, tension: f32) { curve(at, pen, spots(points, count)?, tension, false, 0, count - 1)?; }
    fn GdipDrawCurve2I(at: Its<Graphics>, pen: Its<Pen>, points: *const [i32; 2], count: i32, tension: f32) { curve(at, pen, spots_i(points, count)?, tension, false, 0, count - 1)?; }
    fn GdipDrawCurve3(at: Its<Graphics>, pen: Its<Pen>, points: *const Spot, count: i32, from: i32, pieces: i32, tension: f32) { curve(at, pen, spots(points, count)?, tension, false, from, pieces)?; }
    fn GdipDrawCurve3I(at: Its<Graphics>, pen: Its<Pen>, points: *const [i32; 2], count: i32, from: i32, pieces: i32, tension: f32) { curve(at, pen, spots_i(points, count)?, tension, false, from, pieces)?; }
    fn GdipDrawClosedCurve(at: Its<Graphics>, pen: Its<Pen>, points: *const Spot, count: i32) { curve(at, pen, spots(points, count)?, 0.5, true, 0, count)?; }
    fn GdipDrawClosedCurveI(at: Its<Graphics>, pen: Its<Pen>, points: *const [i32; 2], count: i32) { curve(at, pen, spots_i(points, count)?, 0.5, true, 0, count)?; }
    fn GdipDrawClosedCurve2(at: Its<Graphics>, pen: Its<Pen>, points: *const Spot, count: i32, tension: f32) { curve(at, pen, spots(points, count)?, tension, true, 0, count)?; }
    fn GdipDrawClosedCurve2I(at: Its<Graphics>, pen: Its<Pen>, points: *const [i32; 2], count: i32, tension: f32) { curve(at, pen, spots_i(points, count)?, tension, true, 0, count)?; }

    fn GdipFillRectangle(at: Its<Graphics>, brush: Its<Paint>, x: f32, y: f32, w: f32, h: f32) { if some(field(x, y, w, h)) { fill(at, brush, |s| s.rect(field(x, y, w, h)))?; } }
    fn GdipFillRectangleI(at: Its<Graphics>, brush: Its<Paint>, x: i32, y: i32, w: i32, h: i32) { if some(f4(x, y, w, h)) { fill(at, brush, |s| s.rect(f4(x, y, w, h)))?; } }
    fn GdipFillRectangles(at: Its<Graphics>, brush: Its<Paint>, from: *const Field, count: i32) { need(count, 1)?; let all = list(from, count)?; fill(at, brush, |s| all.iter().filter(|r| some(**r)).for_each(|r| s.rect(*r)))?; }
    fn GdipFillRectanglesI(at: Its<Graphics>, brush: Its<Paint>, from: *const Whole, count: i32) { need(count, 1)?; let all = list(from, count)?; fill(at, brush, |s| all.iter().map(|r| as_field(*r)).filter(|r| some(*r)).for_each(|r| s.rect(r)))?; }
    fn GdipFillEllipse(at: Its<Graphics>, brush: Its<Paint>, x: f32, y: f32, w: f32, h: f32) { fill(at, brush, |s| s.oval(field(x, y, w, h)))?; }
    fn GdipFillEllipseI(at: Its<Graphics>, brush: Its<Paint>, x: i32, y: i32, w: i32, h: i32) { fill(at, brush, |s| s.oval(f4(x, y, w, h)))?; }
    fn GdipFillPie(at: Its<Graphics>, brush: Its<Paint>, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) { fill(at, brush, |s| s.pie(field(x, y, w, h), start, sweep))?; }
    fn GdipFillPieI(at: Its<Graphics>, brush: Its<Paint>, x: i32, y: i32, w: i32, h: i32, start: f32, sweep: f32) { fill(at, brush, |s| s.pie(f4(x, y, w, h), start, sweep))?; }
    fn GdipFillPolygon(at: Its<Graphics>, brush: Its<Paint>, points: *const Spot, count: i32, how: u32) { let p = spots(points, count)?; fill(at, brush, |s| { s.winding = how == 1; s.polygon(&p) })?; }
    fn GdipFillPolygonI(at: Its<Graphics>, brush: Its<Paint>, points: *const [i32; 2], count: i32, how: u32) { let p = spots_i(points, count)?; fill(at, brush, |s| { s.winding = how == 1; s.polygon(&p) })?; }
    fn GdipFillPolygon2(at: Its<Graphics>, brush: Its<Paint>, points: *const Spot, count: i32) { let p = spots(points, count)?; fill(at, brush, |s| { s.winding = false; s.polygon(&p) })?; }
    fn GdipFillPolygon2I(at: Its<Graphics>, brush: Its<Paint>, points: *const [i32; 2], count: i32) { let p = spots_i(points, count)?; fill(at, brush, |s| { s.winding = false; s.polygon(&p) })?; }
    fn GdipFillPath(at: Its<Graphics>, brush: Its<Paint>, path: Its<Shape>) { let path = on(path)?; on(at)?.fill(path, on(brush)?)?; }
    fn GdipFillClosedCurve(at: Its<Graphics>, brush: Its<Paint>, points: *const Spot, count: i32) { let p = spots(points, count)?; fill(at, brush, |s| { s.winding = false; s.through(&p, 0.5, true, 0, p.len()); })?; }
    fn GdipFillClosedCurveI(at: Its<Graphics>, brush: Its<Paint>, points: *const [i32; 2], count: i32) { let p = spots_i(points, count)?; fill(at, brush, |s| { s.winding = false; s.through(&p, 0.5, true, 0, p.len()); })?; }
    fn GdipFillClosedCurve2(at: Its<Graphics>, brush: Its<Paint>, points: *const Spot, count: i32, tension: f32, how: u32) { let p = spots(points, count)?; fill(at, brush, |s| { s.winding = how == 1; s.through(&p, tension, true, 0, p.len()); })?; }
    fn GdipFillClosedCurve2I(at: Its<Graphics>, brush: Its<Paint>, points: *const [i32; 2], count: i32, tension: f32, how: u32) { let p = spots_i(points, count)?; fill(at, brush, |s| { s.winding = how == 1; s.through(&p, tension, true, 0, p.len()); })?; }
    fn GdipFillRegion(at: Its<Graphics>, brush: Its<Paint>, region: Its<Region>) {
        let (g, brush, region) = (on(at)?, on(brush)?, on(region)?);
        let by = g.device();
        let area = g.area()?;
        let mask = region.mask(&by, area).unwrap_or_else(|| Mask::all(area));
        g.brushed(&mask, brush, &by)?;
    }
}
fn curve(at: Its<Graphics>, pen: Its<Pen>, points: Vec<Spot>, tension: f32, closed: bool, from: i32, count: i32) -> Done {
    let (from, count) = (usize::try_from(from).map_err(|_| INVALID)?, usize::try_from(count).map_err(|_| INVALID)?);
    let mut one = Shape::default();
    if !one.through(&points, tension, closed, from, count) {
        return Err(INVALID);
    }
    on(at)?.stroke(&one, on(pen)?)
}

fn image_at(at: Its<Graphics>, image: Its<Image>, x: f32, y: f32) -> Done {
    let (g, image) = (on(at)?, on(image)?);
    let (w, h) = g.natural(image);
    g.picture(image, corners(field(x, y, w, h)), whole(image), ptr::null_mut())
}
fn whole(image: &Image) -> Field {
    field(0., 0., image.width as f32, image.height as f32)
}
fn part_at(at: Its<Graphics>, image: Its<Image>, x: f32, y: f32, from: Field, unit: u32) -> Done {
    let (g, image) = (on(at)?, on(image)?);
    let from = in_pixels(image, from, unit)?;
    let (w, h) = g.natural(image);
    let (w, h) = (w * from.width / image.width as f32, h * from.height / image.height as f32);
    g.picture(image, corners(field(x, y, w, h)), from, ptr::null_mut())
}
fn image_in(at: Its<Graphics>, image: Its<Image>, to: Field, from: Option<(Field, u32)>, how: Its<Attributes>) -> Done {
    let (g, image) = (on(at)?, on(image)?);
    let from = from.map_or(Ok(whole(image)), |(r, unit)| in_pixels(image, r, unit))?;
    g.picture(image, corners(to), from, how)
}
fn image_on(at: Its<Graphics>, image: Its<Image>, to: Vec<Spot>, from: Option<(Field, u32)>, how: Its<Attributes>) -> Done {
    let to = <[Spot; 3]>::try_from(to).map_err(|all| if all.len() == 4 { NOT_MADE } else { INVALID })?;
    let (g, image) = (on(at)?, on(image)?);
    let from = from.map_or(Ok(whole(image)), |(r, unit)| in_pixels(image, r, unit))?;
    g.picture(image, to, from, how)
}
/// A picture that is drawn often, as it is.
pub struct Ready(Image);
impl Known for Ready { const KIND: u32 = 0x5265_6164; }
flat! {
    fn GdipDrawImage(at: Its<Graphics>, image: Its<Image>, x: f32, y: f32) { image_at(at, image, x, y)?; }
    fn GdipDrawImageI(at: Its<Graphics>, image: Its<Image>, x: i32, y: i32) { image_at(at, image, x as f32, y as f32)?; }
    fn GdipDrawImageRect(at: Its<Graphics>, image: Its<Image>, x: f32, y: f32, w: f32, h: f32) { image_in(at, image, field(x, y, w, h), None, ptr::null_mut())?; }
    fn GdipDrawImageRectI(at: Its<Graphics>, image: Its<Image>, x: i32, y: i32, w: i32, h: i32) { image_in(at, image, f4(x, y, w, h), None, ptr::null_mut())?; }
    fn GdipDrawImagePoints(at: Its<Graphics>, image: Its<Image>, to: *const Spot, count: i32) { image_on(at, image, spots(to, count)?, None, ptr::null_mut())?; }
    fn GdipDrawImagePointsI(at: Its<Graphics>, image: Its<Image>, to: *const [i32; 2], count: i32) { image_on(at, image, spots_i(to, count)?, None, ptr::null_mut())?; }
    fn GdipDrawImagePointRect(at: Its<Graphics>, image: Its<Image>, x: f32, y: f32, sx: f32, sy: f32, sw: f32, sh: f32, unit: u32) { part_at(at, image, x, y, field(sx, sy, sw, sh), unit)?; }
    fn GdipDrawImagePointRectI(at: Its<Graphics>, image: Its<Image>, x: i32, y: i32, sx: i32, sy: i32, sw: i32, sh: i32, unit: u32) { part_at(at, image, x as f32, y as f32, f4(sx, sy, sw, sh), unit)?; }
    fn GdipDrawImageRectRect(at: Its<Graphics>, image: Its<Image>, x: f32, y: f32, w: f32, h: f32, sx: f32, sy: f32, sw: f32, sh: f32, unit: u32, how: Its<Attributes>, _ask: Word, _with: Word) { image_in(at, image, field(x, y, w, h), Some((field(sx, sy, sw, sh), unit)), how)?; }
    fn GdipDrawImageRectRectI(at: Its<Graphics>, image: Its<Image>, x: i32, y: i32, w: i32, h: i32, sx: i32, sy: i32, sw: i32, sh: i32, unit: u32, how: Its<Attributes>, _ask: Word, _with: Word) { image_in(at, image, f4(x, y, w, h), Some((f4(sx, sy, sw, sh), unit)), how)?; }
    fn GdipDrawImagePointsRect(at: Its<Graphics>, image: Its<Image>, to: *const Spot, count: i32, sx: f32, sy: f32, sw: f32, sh: f32, unit: u32, how: Its<Attributes>, _ask: Word, _with: Word) { image_on(at, image, spots(to, count)?, Some((field(sx, sy, sw, sh), unit)), how)?; }
    fn GdipDrawImagePointsRectI(at: Its<Graphics>, image: Its<Image>, to: *const [i32; 2], count: i32, sx: i32, sy: i32, sw: i32, sh: i32, unit: u32, how: Its<Attributes>, _ask: Word, _with: Word) { image_on(at, image, spots_i(to, count)?, Some((f4(sx, sy, sw, sh), unit)), how)?; }
    fn GdipCreateCachedBitmap(image: Its<Image>, at: Its<Graphics>, to: *mut Its<Ready>) { on(at)?; let image = on(image)?; make(to, Ready(image.part([0, 0, image.width, image.height], pixel::PARGB)?))?; }
    fn GdipDeleteCachedBitmap(at: Its<Ready>) { end(at)?; }
    fn GdipDrawCachedBitmap(at: Its<Graphics>, ready: Its<Ready>, x: i32, y: i32) {
        let (g, image) = (on(at)?, &on(ready)?.0);
        let by = g.device();
        // Only moved: neither turned nor made larger.
        if (by.a, by.b, by.c, by.d) != (1., 0., 0., 1.) { return Err(WRONG_STATE) }
        let p = by.of(s2(x, y).fine());
        let (left, top) = (libm::floor(p.x + 0.5) as i32, libm::floor(p.y + 0.5) as i32);
        let mask = Mask::all(Area::new(left, top, left + image.width as i32, top + image.height as i32));
        let all = image.all();
        let width = image.width;
        g.paint(&mask, |x, y| all[(y - top) as usize * width + (x - left) as usize])?;
    }
}
/// The colours a screen of few would have; there is none.
#[unsafe(no_mangle)]
pub extern "system" fn GdipCreateHalftonePalette() -> Word {
    0
}
