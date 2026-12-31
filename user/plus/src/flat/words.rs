//! Texts: families, fonts, how a text is set, and drawing it. What letters
//! look like GDI is asked.

use alloc::{collections::BTreeMap, rc::Rc, string::String, vec, vec::Vec};

use wolfos_cocoa::paint::{Area, Mask};
use wolfos_cocoa::path::Path;
use wolfos_cocoa::shape::{Matrix, Point};

use super::brushes::Paint;
use super::drawing::Graphics;
use super::pictures::{CreateCompatibleDC, DOTS};
use super::shapes::SAME;
use super::*;
use crate::path::{Field, Shape, Spot, field, outline, spot};
use crate::region::{How, Region, fine};
use crate::text::{self, Format, Laid, Letters, NO_CLIP, NO_WRAP, TIGHT, UPRIGHT, WHOLE_LINES};

/// LOGFONTW
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Wanted {
    height: i32,
    width: i32,
    angle: [i32; 2],
    weight: i32,
    italic: u8,
    underline: u8,
    strike: u8,
    charset: u8,
    precision: [u8; 3],
    pitch: u8,
    face: [u16; 32],
}
/// GLYPHMETRICS
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Metrics {
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    next: [i16; 2],
}
#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn SelectObject(dc: Word, object: Word) -> Word;
    fn CreateFontIndirectW(from: *const Wanted) -> Word;
    fn GetCurrentObject(dc: Word, kind: u32) -> Word;
    fn GetObjectW(object: Word, bytes: i32, to: *mut c_void) -> i32;
    fn GetGlyphOutlineW(dc: Word, ch: u32, format: u32, metrics: *mut Metrics, bytes: u32, to: *mut u32, by: *const [i32; 4]) -> u32;
}
/// One and nothing, as numbers of 16 bits and as many behind the point.
const UPRIGHT_LETTERS: [i32; 4] = [0x1_0000, 0, 0, 0x1_0000];
const GONE: u32 = u32::MAX;

/// What a letter looks like, but for its size.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Look {
    fixed: bool,
    bold: bool,
    slanted: bool,
}
/// Pixels of one letter, and where they lie from where it stands.
struct Drawn {
    x: i32,
    y: i32,
    width: usize,
    covers: Vec<u8>,
}
struct Seen {
    dc: Word,
    fonts: BTreeMap<(Look, u16), Word>,
    widths: BTreeMap<(Look, u16, char), i32>,
    outlines: BTreeMap<(Look, char), Rc<Path>>,
    drawn: BTreeMap<(Look, u16, char), Rc<Drawn>>,
    bytes: usize,
}
static mut KNOWN: Seen = Seen { dc: 0, fonts: BTreeMap::new(), widths: BTreeMap::new(), outlines: BTreeMap::new(), drawn: BTreeMap::new(), bytes: 0 };
/// How large letters are asked for whose outlines are wanted.
const LARGE: u16 = 1000;
/// Bytes of letters that are kept.
const KEPT: usize = 1 << 21;
fn known() -> &'static mut Seen {
    // SAFETY: only one thread is here, as `alone` says, and nobody keeps it.
    unsafe { &mut *&raw mut KNOWN }
}
impl Seen {
    /// Ask GDI for a letter.
    fn ask(&mut self, look: Look, em: u16, ch: char, format: u32) -> (Metrics, Vec<u32>) {
        let mut metrics = Metrics::default();
        // SAFETY: a device context of ours; the room is as large as it said.
        unsafe {
            if self.dc == 0 {
                self.dc = CreateCompatibleDC(0);
            }
            let font = *self.fonts.entry((look, em)).or_insert_with(|| CreateFontIndirectW(&wanted(look, em)));
            SelectObject(self.dc, font);
            let bytes = GetGlyphOutlineW(self.dc, ch.into(), format, &raw mut metrics, 0, ptr::null_mut(), &UPRIGHT_LETTERS);
            if bytes == GONE || bytes == 0 || format == 0 {
                return (metrics, Vec::new());
            }
            let mut all = vec![0u32; bytes.div_ceil(4) as usize];
            GetGlyphOutlineW(self.dc, ch.into(), format, &raw mut metrics, bytes, all.as_mut_ptr(), &UPRIGHT_LETTERS);
            (metrics, all)
        }
    }
    fn width(&mut self, look: Look, em: u16, ch: char) -> i32 {
        if let Some(wide) = self.widths.get(&(look, em, ch)) {
            return *wide;
        }
        let wide = self.ask(look, em, ch, 0).0.next[0].into();
        self.widths.insert((look, em, ch), wide);
        wide
    }
    /// Its outline, for an em of one, up along y as pixels go.
    fn outline(&mut self, look: Look, ch: char) -> Rc<Path> {
        if let Some(path) = self.outlines.get(&(look, ch)) {
            return path.clone();
        }
        let path = Rc::new(outline_of(&self.ask(look, LARGE, ch, 2).1).moved(&Matrix::scale(1. / f64::from(LARGE), -1. / f64::from(LARGE))));
        self.outlines.insert((look, ch), path.clone());
        path
    }
    fn drawn(&mut self, look: Look, em: u16, ch: char) -> Rc<Drawn> {
        if let Some(one) = self.drawn.get(&(look, em, ch)) {
            return one.clone();
        }
        let (metrics, all) = self.ask(look, em, ch, 6);
        let width = if all.is_empty() { 0 } else { metrics.width as usize };
        let bytes: Vec<u8> = all.iter().flat_map(|n| n.to_le_bytes()).collect();
        // 64 is all of it.
        let covers: Vec<u8> = bytes.chunks(width.next_multiple_of(4).max(1)).flat_map(|row| row[..width].iter().map(|&n| (u32::from(n) * 255 / 64).min(255) as u8)).collect();
        self.bytes += covers.len() + 64;
        if self.bytes > KEPT {
            self.drawn.clear();
            self.bytes = covers.len() + 64;
        }
        let one = Rc::new(Drawn { x: metrics.x, y: -metrics.y, width, covers });
        self.drawn.insert((look, em, ch), one.clone());
        one
    }
}
fn wanted(look: Look, em: u16) -> Wanted {
    let mut new = Wanted { height: -i32::from(em), weight: if look.bold { 700 } else { 400 }, italic: look.slanted.into(), charset: 1, pitch: if look.fixed { 0x31 } else { 0x22 }, ..Wanted::default() };
    set_name(&mut new.face, if look.fixed { "Courier New" } else { SANS });
    new
}
fn set_name(to: &mut [u16; 32], name: &str) {
    *to = [0; 32];
    to.iter_mut().take(31).zip(name.encode_utf16()).for_each(|(to, unit)| *to = unit);
}
/// A TTPOLYGONHEADER after the other: lines, and curves with one point beside
/// the way.
fn outline_of(all: &[u32]) -> Path {
    let mut path = Path::default();
    let point = |at: usize| Some(Point { x: f64::from(*all.get(at)? as i32) / 65536., y: f64::from(*all.get(at + 1)? as i32) / 65536. });
    let mut at = 0;
    while let (Some(&bytes), Some(start)) = (all.get(at), point(at + 2)) {
        let stop = at + (bytes as usize / 4).max(4);
        path.go(start.x, start.y);
        at += 4;
        while at < stop && let Some(&head) = all.get(at) {
            let (kind, count) = (head & 0xffff, (head >> 16) as usize);
            for n in 0..count {
                let Some(p) = point(at + 1 + 2 * n) else { return path };
                match kind {
                    1 => path.line(p.x, p.y),
                    _ if n + 1 < count => {
                        let next = point(at + 3 + 2 * n).unwrap_or(p);
                        // Between two that lie beside it, it goes through the middle.
                        path.bow(p, if n + 2 == count { next } else { Point { x: (p.x + next.x) / 2., y: (p.y + next.y) / 2. } });
                    }
                    _ => {}
                }
            }
            at += 1 + 2 * count;
        }
        path.close();
        at = stop;
    }
    path
}

const SANS: &str = "Noto Sans";
const FIXED: [&str; 7] = ["Courier", "Consolas", "Lucida Console", "Fixedsys", "Terminal", "Cascadia", "Monospace"];
/// Names programs know that the one family there is stands for.
const OTHERS: [&str; 26] = [
    "Segoe UI", "Arial", "Tahoma", "Verdana", "Microsoft Sans Serif", "MS Sans Serif", "MS Shell Dlg", "MS Shell Dlg 2", "Helvetica", "Calibri", "Trebuchet MS", "Times New Roman", "Times", "Georgia", "Cambria", "MS Serif", "System", "Lucida Sans Unicode",
    "MS UI Gothic", "MS Gothic", "Meiryo", "Yu Gothic", "Microsoft YaHei", "SimSun", "Malgun Gothic", "DejaVu Sans",
];
#[derive(Clone)]
pub struct Family {
    name: String,
    fixed: bool,
}
impl Known for Family { const KIND: u32 = 0x4661_6d69; }
impl Family {
    fn of(name: &str) -> Option<Self> {
        let starts = |all: &[&str]| all.iter().any(|one| name.get(..one.len()).is_some_and(|part| part.eq_ignore_ascii_case(one)));
        let fixed = starts(&FIXED);
        (fixed || name.eq_ignore_ascii_case(SANS) || starts(&OTHERS)).then(|| Self { name: name.into(), fixed })
    }
    /// The same for any name, as GDI does it.
    fn like(name: &str, pitch: u8) -> Self {
        Self::of(name).unwrap_or_else(|| Self { name: if name.is_empty() { SANS.into() } else { name.into() }, fixed: pitch & 3 == 1 })
    }
}
/// Units of an em, and what of them is above and below a line, as GDI has it.
const EM: u16 = 2048;
const UP: f32 = 0.93;
const DOWN: f32 = 0.24;
const BOLD: u32 = 1;
const SLANTED: u32 = 2;
const UNDERLINED: u32 = 4;
const STRUCK: u32 = 8;

#[derive(Clone)]
pub struct Font {
    family: Family,
    style: u32,
    em: f32,
    unit: u32,
}
impl Known for Font { const KIND: u32 = 0x466f_6e74; }
impl Font {
    /// Its size in pixels of so many an inch, or none if it is one of the world.
    fn pixels(&self, dots: f32) -> Option<f32> {
        Some(self.em * match self.unit { 3 => dots / 72., 4 => dots, 5 => dots / 300., 6 => dots / 25.4, 2 => 1., _ => return None })
    }
    /// Its size in the world of something that draws.
    fn world(&self, g: &Graphics) -> f32 {
        self.pixels(g.dots.1).map_or(self.em, |n| n / g.page_scale())
    }
}

/// A size letters are set in: whole pixels as GDI draws them, or any.
struct Size {
    look: Look,
    em: f32,
    whole: bool,
}
impl Letters for Size {
    fn advance(&mut self, ch: char) -> f32 {
        if self.whole { known().width(self.look, self.em as u16, ch) as f32 } else { known().width(self.look, LARGE, ch) as f32 * self.em / f32::from(LARGE) }
    }
    fn em(&self) -> f32 {
        self.em
    }
    fn up(&self) -> f32 {
        self.em * UP
    }
    fn down(&self) -> f32 {
        self.em * DOWN
    }
    fn line(&self) -> f32 {
        self.em * (UP + DOWN)
    }
}
/// A text with a place for every letter, in units of the world or in pixels.
pub struct Shaped {
    pub laid: Laid,
    look: Look,
    style: u32,
    em: f32,
    whole: bool,
    /// From where it was set to where it is.
    by: Matrix,
}
impl Shaped {
    pub fn of(text: &[u16], family: &Family, style: u32, em: f32, place: Field, format: Its<Format>) -> Result<Self, u32> {
        if !(em > 0.) {
            return Err(INVALID);
        }
        Ok(Self::set(text, family, style, em, place, &format_of(format)?, false))
    }
    fn set(text: &[u16], family: &Family, style: u32, em: f32, place: Field, format: &Format, whole: bool) -> Self {
        let look = Look { fixed: family.fixed, bold: style & BOLD != 0, slanted: style & SLANTED != 0 };
        let laid = text::set(text, (place.width, place.height), format, &mut Size { look, em, whole });
        let at = Matrix::move_by(place.x.into(), place.y.into());
        // Lines from top to bottom, the first one at the right.
        let by = if format.flags & UPRIGHT != 0 {
            let right = if place.width > 0. { place.width } else { laid.height };
            Matrix { a: 0., b: 1., c: -1., d: 0., tx: right.into(), ty: 0. }.then(&at)
        } else {
            at
        };
        Self { laid, look, style, em, whole, by }
    }
    /// Lines under and through it.
    fn lines(&self) -> Vec<Field> {
        let thick = (self.em / 14.).max(if self.whole { 1. } else { 0. });
        let round = |n: f32| if self.whole { libm::roundf(n) } else { n };
        let mut all = Vec::new();
        for row in &self.laid.rows {
            let base = row.top + self.em * UP;
            if row.width > 0. {
                all.extend((self.style & UNDERLINED != 0).then(|| field(row.x, round(base + self.em * 0.1), row.width, round(thick))));
                all.extend((self.style & STRUCK != 0).then(|| field(row.x, round(base - self.em * 0.28), row.width, round(thick))));
            }
        }
        all.extend(self.laid.letters.iter().filter(|l| l.underlined).map(|l| field(l.x, round(l.y + self.em * 0.1), l.width, round(thick))));
        all
    }
    /// All of it as one figure.
    pub fn shape(&self) -> Shape {
        let mut path = Path::default();
        let em = f64::from(self.em);
        for letter in &self.laid.letters {
            path.add(&known().outline(self.look, letter.ch), &Matrix::scale(em, em).then(&Matrix::move_by(letter.x.into(), letter.y.into())));
        }
        self.lines().iter().for_each(|r| path.rect(fine(*r)));
        Shape::from_path(&path.moved(&self.by), true)
    }
    /// The same for a figure whose holes count: letters that are drawn bold are
    /// several outlines in one place.
    pub fn figure(&self) -> Shape {
        if self.look.bold { outline(&self.shape()) } else { self.shape() }
    }
    fn bounds(&self) -> Field {
        // As far as it reaches, with the room beside it.
        let rows = &self.laid.rows;
        let (Some(first), widest) = (rows.first(), rows.iter().max_by(|a, b| a.width.total_cmp(&b.width))) else { return field(self.by.tx as f32, self.by.ty as f32, 0., 0.) };
        let widest = widest.unwrap_or(first);
        let margin = (self.laid.width - widest.width) / 2.;
        let r = self.by.of_rect(fine(field(widest.x - margin, first.top, self.laid.width, self.laid.height)));
        field(r.at.x as f32, r.at.y as f32, r.size.width as f32, r.size.height as f32)
    }
    /// How much of each pixel its letters cover.
    fn mask(&self, one_bit: bool) -> Mask {
        let mut drawn = Vec::new();
        let mut area: Option<Area> = None;
        let mut also = |a: Area| if !a.is_empty() { area = Some(area.map_or(a, |b| Area::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom)))) };
        let whole = |n: f64| libm::floor(n + 0.5) as i32;
        for letter in &self.laid.letters {
            let one = known().drawn(self.look, self.em as u16, letter.ch);
            if one.width > 0 {
                let (x, y) = (whole(f64::from(letter.x) + self.by.tx) + one.x, whole(f64::from(letter.y) + self.by.ty) + one.y);
                also(Area::new(x, y, x + one.width as i32, y + (one.covers.len() / one.width) as i32));
                drawn.push((x, y, one));
            }
        }
        let lines: Vec<Area> = self.lines().iter().map(|r| {
            let (x, y) = (whole(f64::from(r.x) + self.by.tx), whole(f64::from(r.y) + self.by.ty));
            Area::new(x, y, x + whole(r.width.into()), y + whole(r.height.into()).max(1))
        }).collect();
        lines.iter().for_each(|a| also(*a));
        let area = area.unwrap_or_default();
        let mut mask = Mask { area, covers: vec![0; area.width() * area.height()] };
        let width = area.width();
        for (x, y, one) in drawn {
            for (n, row) in one.covers.chunks(one.width).enumerate() {
                let to = &mut mask.covers[(y - area.top) as usize * width + n * width + (x - area.left) as usize..][..one.width];
                to.iter_mut().zip(row).for_each(|(to, n)| *to = (*to).max(if one_bit { if *n >= 128 { 255 } else { 0 } } else { *n }));
            }
        }
        for a in lines {
            for y in a.top..a.bottom {
                mask.covers[(y - area.top) as usize * width + (a.left - area.left) as usize..][..a.width()].fill(255);
            }
        }
        mask
    }
}
fn format_of(at: Its<Format>) -> Result<Format, u32> {
    if at.is_null() { Ok(Format::default()) } else { on(at).cloned() }
}
/// A text set for something that draws, and what brings it into pixels. Letters
/// that are neither turned nor stretched are GDI's own.
fn set_for(g: &Graphics, text: &[u16], font: &Font, place: Field, format: &Format) -> (Shaped, Matrix) {
    let by = g.device();
    let em = font.world(g);
    let pixels = f64::from(em) * by.a;
    let plain = by.b.abs() < 1e-6 && by.c.abs() < 1e-6 && (by.a - by.d).abs() < 1e-6 && by.a > 0. && format.flags & UPRIGHT == 0 && g.hint() != 4 && (0.5..1000.).contains(&pixels);
    if !plain {
        return (Shaped::set(text, &font.family, font.style, em, place, format, false), by);
    }
    let r = by.of_rect(fine(place));
    let place = field(r.at.x as f32, r.at.y as f32, r.size.width as f32, r.size.height as f32);
    let mut format = format.clone();
    format.tabs.0 *= by.a as f32;
    format.tabs.1.iter_mut().for_each(|n| *n *= by.a as f32);
    (Shaped::set(text, &font.family, font.style, libm::round(pixels).max(1.) as f32, place, &format, true), SAME)
}
/// A rectangle of `Shaped` in units of the world.
fn back(g: &Graphics, by: &Matrix, r: Field) -> Field {
    if *by != SAME {
        return r;
    }
    let r = g.device().back().unwrap_or(SAME).of_rect(fine(r));
    field(r.at.x as f32, r.at.y as f32, r.size.width as f32, r.size.height as f32)
}
fn draw(g: &mut Graphics, text: &Shaped, by: &Matrix, paint: &Paint, clip: Option<Field>) -> Done {
    let kept = clip.map(|r| g.clip_to(r));
    let done = if text.whole { g.letters(&text.mask(matches!(g.hint(), 1 | 2)), paint) } else { g.outlines(&text.shape(), paint, by) };
    if let Some(kept) = kept {
        g.clip_back(kept);
    }
    done
}

fn from_log(log: &Wanted) -> Font {
    let name: String = char::decode_utf16(log.face.iter().copied().take_while(|u| *u != 0)).map(|c| c.unwrap_or(' ')).collect();
    let em = match log.height {
        0 => 12.,
        n if n < 0 => -n as f32,
        n => libm::roundf(n as f32 / (UP + DOWN)),
    };
    let style = if log.weight >= 600 { BOLD } else { 0 } | if log.italic != 0 { SLANTED } else { 0 } | if log.underline != 0 { UNDERLINED } else { 0 } | if log.strike != 0 { STRUCK } else { 0 };
    Font { family: Family::like(&name, log.pitch), style, em, unit: 0 }
}
fn to_log(font: &Font, g: Its<Graphics>) -> Result<Wanted, u32> {
    let g = on(g)?;
    let em = font.pixels(g.dots.1).unwrap_or_else(|| font.em * g.device().by() as f32);
    let look = Look { fixed: font.family.fixed, bold: font.style & BOLD != 0, slanted: font.style & SLANTED != 0 };
    let mut log = Wanted { height: -libm::roundf(em) as i32, underline: (font.style & UNDERLINED != 0).into(), strike: (font.style & STRUCK != 0).into(), ..wanted(look, 1) };
    set_name(&mut log.face, &font.family.name);
    Ok(log)
}
/// The same with a name of one byte a letter.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Narrow {
    head: [u8; 28],
    face: [u8; 32],
}
fn widen(from: Narrow) -> Wanted {
    let mut new = Wanted::default();
    // SAFETY: both start with the same 28 bytes of plain numbers.
    unsafe { ptr::copy_nonoverlapping(from.head.as_ptr(), (&raw mut new).cast::<u8>(), 28) };
    new.face.iter_mut().zip(from.face.iter().take_while(|b| **b != 0)).for_each(|(to, b)| *to = (*b).into());
    new
}
fn narrow(from: &Wanted) -> Narrow {
    let mut new = Narrow { head: [0; 28], face: [0; 32] };
    // SAFETY: as above.
    unsafe { ptr::copy_nonoverlapping((&raw const *from).cast::<u8>(), new.head.as_mut_ptr(), 28) };
    new.face.iter_mut().zip(from.face).for_each(|(to, unit)| *to = u8::try_from(unit).ok().filter(u8::is_ascii).unwrap_or(if unit == 0 { 0 } else { b'?' }));
    new
}

/// The families there are.
pub struct Collection(Vec<Its<Family>>);
impl Known for Collection { const KIND: u32 = 0x436f_6c6c; }
fn generic(to: *mut Its<Family>, name: &str) -> Done {
    make(to, Family::like(name, 0))
}
fn units_of(at: Its<Family>, to: *mut u16, units: f32) -> Done {
    on(at)?;
    put(to, libm::roundf(units) as u16)
}
flat! {
    fn GdipCreateFontFamilyFromName(name: *const u16, _from: Its<Collection>, to: *mut Its<Family>) {
        if name.is_null() { return Err(INVALID) }
        make(to, Family::of(&String::from_utf16_lossy(units(name, -1)?)).ok_or(NO_FAMILY)?)?;
    }
    fn GdipCloneFontFamily(from: Its<Family>, to: *mut Its<Family>) { make(to, on(from)?.clone())?; }
    fn GdipDeleteFontFamily(at: Its<Family>) { end(at)?; }
    fn GdipGetGenericFontFamilySansSerif(to: *mut Its<Family>) { generic(to, "Microsoft Sans Serif")?; }
    fn GdipGetGenericFontFamilySerif(to: *mut Its<Family>) { generic(to, "Times New Roman")?; }
    fn GdipGetGenericFontFamilyMonospace(to: *mut Its<Family>) { generic(to, "Courier New")?; }
    fn GdipGetFamilyName(at: Its<Family>, to: *mut [u16; 32], _language: u16) { let mut name = [0; 32]; set_name(&mut name, &on(at)?.name); put(to, name)?; }
    fn GdipIsStyleAvailable(at: Its<Family>, _style: i32, to: *mut i32) { on(at)?; put(to, 1)?; }
    fn GdipGetEmHeight(at: Its<Family>, _style: i32, to: *mut u16) { units_of(at, to, EM.into())?; }
    fn GdipGetCellAscent(at: Its<Family>, _style: i32, to: *mut u16) { units_of(at, to, f32::from(EM) * UP)?; }
    fn GdipGetCellDescent(at: Its<Family>, _style: i32, to: *mut u16) { units_of(at, to, f32::from(EM) * DOWN)?; }
    fn GdipGetLineSpacing(at: Its<Family>, _style: i32, to: *mut u16) { units_of(at, to, f32::from(EM) * (UP + DOWN))?; }
    fn GdipNewInstalledFontCollection(to: *mut Its<Collection>) {
        let mut all = Vec::new();
        for name in [SANS, "Courier New"] { let mut one = ptr::null_mut(); make(&raw mut one, Family::like(name, 0))?; all.push(one); }
        make(to, Collection(all))?;
    }
    fn GdipNewPrivateFontCollection(to: *mut Its<Collection>) { make(to, Collection(Vec::new()))?; }
    fn GdipDeletePrivateFontCollection(at: *mut Its<Collection>) { end(get(at)?)?; put(at, ptr::null_mut())?; }
    fn GdipGetFontCollectionFamilyCount(at: Its<Collection>, to: *mut i32) { put(to, on(at)?.0.len() as i32)?; }
    fn GdipGetFontCollectionFamilyList(at: Its<Collection>, room: i32, to: *mut Its<Family>, count: *mut i32) { let all = &on(at)?.0; let n = all.len().min(room.max(0) as usize); give(&all[..n], to)?; put(count, n as i32)?; }
    // Fonts a program brings along are not read.
    fn GdipPrivateAddFontFile(at: Its<Collection>, _name: *const u16) { on(at)?; return Err(NOT_MADE) }
    fn GdipPrivateAddMemoryFont(at: Its<Collection>, _from: *const u8, _bytes: i32) { on(at)?; return Err(NOT_MADE) }

    fn GdipCreateFont(family: Its<Family>, em: f32, style: i32, unit: u32, to: *mut Its<Font>) {
        if !(em > 0.) || unit == 1 || unit > 6 { return Err(INVALID) }
        make(to, Font { family: on(family)?.clone(), style: style as u32 & 15, em, unit })?;
    }
    fn GdipCreateFontFromDC(dc: Word, to: *mut Its<Font>) {
        let mut log = Wanted::default();
        // SAFETY: the program's device context, and a LOGFONTW.
        if unsafe { GetObjectW(GetCurrentObject(dc, 6), size_of::<Wanted>() as i32, (&raw mut log).cast()) } == 0 { return Err(INVALID) }
        make(to, from_log(&log))?;
    }
    fn GdipCreateFontFromLogfontW(_dc: Word, from: *const Wanted, to: *mut Its<Font>) { make(to, from_log(&get(from)?))?; }
    fn GdipCreateFontFromLogfontA(_dc: Word, from: *const Narrow, to: *mut Its<Font>) { make(to, from_log(&widen(get(from)?)))?; }
    fn GdipCloneFont(from: Its<Font>, to: *mut Its<Font>) { make(to, on(from)?.clone())?; }
    fn GdipDeleteFont(at: Its<Font>) { end(at)?; }
    fn GdipGetFamily(at: Its<Font>, to: *mut Its<Family>) { make(to, on(at)?.family.clone())?; }
    fn GdipGetFontStyle(at: Its<Font>, to: *mut i32) { put(to, on(at)?.style as i32)?; }
    fn GdipGetFontSize(at: Its<Font>, to: *mut f32) { put(to, on(at)?.em)?; }
    fn GdipGetFontUnit(at: Its<Font>, to: *mut u32) { put(to, on(at)?.unit)?; }
    fn GdipGetFontHeight(at: Its<Font>, g: Its<Graphics>, to: *mut f32) { let em = if g.is_null() { on(at)?.pixels(DOTS).unwrap_or(on(at)?.em) } else { on(at)?.world(on(g)?) }; put(to, em * (UP + DOWN))?; }
    fn GdipGetFontHeightGivenDPI(at: Its<Font>, dots: f32, to: *mut f32) { let font = on(at)?; put(to, font.pixels(dots).unwrap_or(font.em) * (UP + DOWN))?; }
    fn GdipGetLogFontW(at: Its<Font>, g: Its<Graphics>, to: *mut Wanted) { put(to, to_log(on(at)?, g)?)?; }
    fn GdipGetLogFontA(at: Its<Font>, g: Its<Graphics>, to: *mut Narrow) { put(to, narrow(&to_log(on(at)?, g)?))?; }
}

impl Known for Format { const KIND: u32 = 0x466f_726d; }
flat! {
    fn GdipCreateStringFormat(flags: u32, language: u16, to: *mut Its<Format>) { make(to, Format { flags, language, trimming: 1, ..Format::default() })?; }
    fn GdipStringFormatGetGenericDefault(to: *mut Its<Format>) { make(to, Format { trimming: 1, ..Format::default() })?; }
    fn GdipStringFormatGetGenericTypographic(to: *mut Its<Format>) { make(to, Format { flags: TIGHT | WHOLE_LINES | NO_CLIP, typographic: true, ..Format::default() })?; }
    fn GdipCloneStringFormat(from: Its<Format>, to: *mut Its<Format>) { make(to, on(from)?.clone())?; }
    fn GdipDeleteStringFormat(at: Its<Format>) { end(at)?; }
    fn GdipSetStringFormatFlags(at: Its<Format>, flags: u32) { on(at)?.flags = flags; }
    fn GdipGetStringFormatFlags(at: Its<Format>, to: *mut u32) { put(to, on(at)?.flags)?; }
    fn GdipSetStringFormatAlign(at: Its<Format>, align: u32) { if align > 2 { return Err(INVALID) } on(at)?.align = align; }
    fn GdipGetStringFormatAlign(at: Its<Format>, to: *mut u32) { put(to, on(at)?.align)?; }
    fn GdipSetStringFormatLineAlign(at: Its<Format>, align: u32) { if align > 2 { return Err(INVALID) } on(at)?.down = align; }
    fn GdipGetStringFormatLineAlign(at: Its<Format>, to: *mut u32) { put(to, on(at)?.down)?; }
    fn GdipSetStringFormatTrimming(at: Its<Format>, how: u32) { if how > 5 { return Err(INVALID) } on(at)?.trimming = how; }
    fn GdipGetStringFormatTrimming(at: Its<Format>, to: *mut u32) { put(to, on(at)?.trimming)?; }
    fn GdipSetStringFormatHotkeyPrefix(at: Its<Format>, how: u32) { if how > 2 { return Err(INVALID) } on(at)?.hotkey = how; }
    fn GdipGetStringFormatHotkeyPrefix(at: Its<Format>, to: *mut u32) { put(to, on(at)?.hotkey)?; }
    fn GdipSetStringFormatTabStops(at: Its<Format>, first: f32, count: i32, from: *const f32) { on(at)?.tabs = (first, list(from, count)?.to_vec()); }
    fn GdipGetStringFormatTabStopCount(at: Its<Format>, to: *mut i32) { put(to, on(at)?.tabs.1.len() as i32)?; }
    fn GdipGetStringFormatTabStops(at: Its<Format>, count: i32, first: *mut f32, to: *mut f32) { let tabs = &on(at)?.tabs; put(first, tabs.0)?; give(&tabs.1[..tabs.1.len().min(count.max(0) as usize)], to)?; }
    fn GdipSetStringFormatDigitSubstitution(at: Its<Format>, language: u16, how: u32) { on(at)?.digits = (language, how); }
    fn GdipGetStringFormatDigitSubstitution(at: Its<Format>, language: *mut u16, how: *mut u32) { let d = on(at)?.digits; if !language.is_null() { put(language, d.0)?; } if !how.is_null() { put(how, d.1)?; } }
    fn GdipSetStringFormatMeasurableCharacterRanges(at: Its<Format>, count: i32, from: *const [i32; 2]) { if count > 32 { return Err(TOO_SMALL) } on(at)?.ranges = list(from, count)?.iter().map(|r| (r[0], r[1])).collect(); }
    fn GdipGetStringFormatMeasurableCharacterRangeCount(at: Its<Format>, to: *mut i32) { put(to, on(at)?.ranges.len() as i32)?; }

    fn GdipMeasureString(at: Its<Graphics>, text: *const u16, count: i32, font: Its<Font>, place: *const Field, format: Its<Format>, to: *mut Field, fits: *mut i32, lines: *mut i32) {
        let (g, format) = (on(at)?, format_of(format)?);
        let (shaped, by) = set_for(g, units(text, count)?, on(font)?, get(place)?, &format);
        put(to, back(g, &by, shaped.bounds()))?;
        if !fits.is_null() { put(fits, shaped.laid.units as i32)?; }
        if !lines.is_null() { put(lines, shaped.laid.rows.len() as i32)?; }
    }
    fn GdipMeasureCharacterRanges(at: Its<Graphics>, text: *const u16, count: i32, font: Its<Font>, place: *const Field, format: Its<Format>, regions: i32, to: *const Its<Region>) {
        let (g, format) = (on(at)?, format_of(format)?);
        let to = list(to, regions)?;
        if to.len() < format.ranges.len() { return Err(INVALID) }
        let (shaped, by) = set_for(g, units(text, count)?, on(font)?, get(place)?, &format);
        for (region, (first, length)) in to.iter().zip(&format.ranges) {
            // A length below nothing counts from the other side.
            let (from, end) = (*first.min(&(first + length)), *first.max(&(first + length)));
            let mut all = Region::Nothing;
            for row in &shaped.laid.rows {
                let mut edges: Option<(f32, f32)> = None;
                for l in shaped.laid.letters[row.letters.clone()].iter().filter(|l| (from..end).contains(&(l.at as i32)) && l.x < row.x + row.width) {
                    edges = Some(edges.map_or((l.x, l.x + l.width), |e| (e.0.min(l.x), e.1.max(l.x + l.width))));
                }
                if let Some((left, right)) = edges {
                    let r = shaped.by.of_rect(fine(field(left, row.top, right - left, shaped.em * (UP + DOWN))));
                    let r = back(g, &by, field(r.at.x as f32, r.at.y as f32, r.size.width as f32, r.size.height as f32));
                    all = all.with(Region::Rect(r), How::Either);
                }
            }
            *on(*region)? = all;
        }
    }
    fn GdipDrawString(at: Its<Graphics>, text: *const u16, count: i32, font: Its<Font>, place: *const Field, format: Its<Format>, brush: Its<Paint>) {
        let (g, format, place) = (on(at)?, format_of(format)?, get(place)?);
        let (shaped, by) = set_for(g, units(text, count)?, on(font)?, place, &format);
        let clip = (format.flags & NO_CLIP == 0 && place.width > 0. && place.height > 0.).then_some(place);
        draw(g, &shaped, &by, on(brush)?, clip)?;
    }
    fn GdipDrawDriverString(at: Its<Graphics>, text: *const u16, count: i32, font: Its<Font>, brush: Its<Paint>, places: *const Spot, flags: i32, by: Its<Matrix>) {
        // Whether they are letters or numbers of glyphs: both are the same for GDI here.
        let (g, text, font) = (on(at)?, units(text, count)?, on(font)?);
        let shaped = placed(g, text, font, places, flags)?;
        let by = super::shapes::maybe_matrix(by)?.then(&g.device());
        g.outlines(&shaped.shape(), on(brush)?, &by)?;
    }
    fn GdipMeasureDriverString(at: Its<Graphics>, text: *const u16, count: i32, font: Its<Font>, places: *const Spot, flags: i32, by: Its<Matrix>, to: *mut Field) {
        let (g, text, font) = (on(at)?, units(text, count)?, on(font)?);
        let shaped = placed(g, text, font, places, flags)?;
        let all = &shaped.laid.letters;
        let corners: Vec<Spot> = all.iter().flat_map(|l| [spot(l.x, l.y - shaped.em * UP), spot(l.x + l.width, l.y + shaped.em * DOWN)]).collect();
        let mut one = Shape::default();
        one.rect(crate::path::around(&corners));
        put(to, one.bounds(&super::shapes::maybe_matrix(by)?))?;
    }
}
/// Letters where a program wants each, or one after the other from there.
fn placed(g: &Graphics, text: &[u16], font: &Font, places: *const Spot, flags: i32) -> Result<Shaped, u32> {
    let format = Format { flags: NO_WRAP | NO_CLIP, typographic: true, ..Format::default() };
    let em = font.world(g);
    let mut shaped = Shaped::set(text, &font.family, font.style, em, field(0., 0., 0., 0.), &format, false);
    let first = get(places)?;
    let mut last = first.x;
    for letter in &mut shaped.laid.letters {
        let p = if flags & 4 != 0 { spot(last, first.y) } else { get(places.wrapping_add(letter.at))? };
        (letter.x, letter.y) = (p.x, p.y);
        last += letter.width;
    }
    if let Some(row) = shaped.laid.rows.first_mut() {
        (row.x, row.top) = (first.x, first.y - em * UP);
    }
    Ok(shaped)
}
