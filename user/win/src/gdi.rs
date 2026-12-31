//! gdi32: pens, brushes, fonts, pictures and areas, and drawing with them into
//! windows and into memory (ADR-0518).
//!
//! What is drawn into a window goes into a picture of the whole window that is
//! in this process; `window` shows what changed of it. There is no screen to
//! draw on besides the program's own windows: a device context of the screen
//! can be asked what it is like, but drawing with it is refused.

use alloc::{borrow::Cow, boxed::Box, collections::BTreeMap, vec, vec::Vec};
use core::{
    mem,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

use crate::{Long, WORD, Word, either};
use crate::font::{self, Look};
use crate::global::Global;
use crate::raw::{bytes, get, maybe, put, room};
use crate::{memory, text};
use wolfos_winpe::dib::{self, Layout};
use wolfos_winpe::paper::Mode;
use wolfos_winpe::glyph::{self, Outline};
use wolfos_winpe::draw::{self, Brush, COPY_PATTERN, COPY_SOURCE, Painter, Picture, Pixels, Place, Point, Region};

/// The whole screen, as programs see it: the largest window there can be.
pub fn screen() -> (i32, i32) {
    static SIZE: AtomicU32 = AtomicU32::new(0);
    let mut size = SIZE.load(Relaxed);
    if size == 0 {
        // It stays so: programs ask at their start.
        let (width, height) = wolfos::Window::most();
        size = width << 16 | height;
        SIZE.store(size, Relaxed);
    }
    ((size >> 16) as i32, (size & 0xffff) as i32)
}

/// A colour as programs write it, 0x00BBGGRR, and the other way around.
pub fn colour(from: u32) -> u32 {
    let from = match from >> 24 {
        // PALETTEINDEX
        1 => PALETTE.get(from as usize & 0xff).copied().unwrap_or(0),
        _ => from,
    };
    (from & 0xff) << 16 | from & 0xff00 | from >> 16 & 0xff
}
/// The twenty colours every palette has, as programs write them.
static PALETTE: [u32; 20] = [
    0, 0x80, 0x8000, 0x8080, 0x80_0000, 0x80_0080, 0x80_8000, 0xc0_c0c0, 0xc0_dcc0, 0xf0_caa6, 0xf0_fbff, 0xa4_a0a0, 0x80_8080, 0xff,
    0xff00, 0xffff, 0xff_0000, 0xff_00ff, 0xff_ff00, 0xff_ffff,
];

#[derive(Clone, Copy)]
struct Pen {
    style: u32,
    width: i32,
    colour: u32,
}
#[derive(Clone)]
enum Fill {
    None,
    Solid(u32),
    /// HS_*
    Hatch(u32, u32),
    /// A picture, and whether it has only the text's two colours.
    Pattern(Picture, bool),
}
/// A LOGFONT.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Font {
    pub height: i32,
    pub width: i32,
    pub angle: [i32; 2],
    pub weight: i32,
    pub italic: u8,
    pub underline: u8,
    pub strike: u8,
    pub charset: u8,
    pub precision: [u8; 3],
    pub pitch: u8,
    pub face: [u16; 32],
}
as_large!(Font: 92, 92);
/// Pixels in the program's own memory: a DIB section.
struct Section {
    layout: Layout,
    at: *mut u8,
    /// To be given back with the bitmap.
    ours: bool,
}
enum Bits {
    Ours(Picture),
    Program(Section),
}
struct Bitmap {
    /// Black and white only.
    mono: bool,
    bits: Bits,
}
impl Section {
    fn row(&self, y: i32) -> &mut [u8] {
        room(self.at.wrapping_add(self.layout.row(y)), self.layout.stride)
    }
}
impl Pixels for Bitmap {
    fn size(&self) -> (i32, i32) {
        match &self.bits {
            Bits::Ours(picture) => picture.size(),
            Bits::Program(section) => (section.layout.width, section.layout.height),
        }
    }
    fn get(&self, x: i32, y: i32) -> u32 {
        match &self.bits {
            Bits::Ours(picture) => picture.get(x, y),
            Bits::Program(section) => section.layout.get(section.row(y), x),
        }
    }
    fn set(&mut self, x: i32, y: i32, colour: u32) {
        match &mut self.bits {
            Bits::Ours(picture) => {
                let light = [16, 8, 0].iter().map(|s| colour >> s & 0xff).sum::<u32>() >= 3 * 128;
                picture.set(x, y, if !self.mono { colour } else if light { 0xff_ffff } else { 0 });
            }
            Bits::Program(section) => section.layout.set(section.row(y), x, colour),
        }
    }
    fn fill(&mut self, y: i32, from: i32, to: i32, colour: u32) {
        match &mut self.bits {
            Bits::Ours(picture) if !self.mono => picture.fill(y, from, to, colour),
            _ => (from..to).for_each(|x| self.set(x, y, colour)),
        }
    }
}

enum Object {
    Pen(Pen),
    Brush(Fill),
    Font(Font),
    Bitmap(Bitmap),
    Region(Region),
    Palette(Vec<u32>),
    Dc(Box<Dc>),
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    /// Can be asked, but not drawn on.
    Screen,
    Memory,
    /// The picture of this outermost window.
    Window(Word),
    /// The page a printer gets next: its bitmap is there while there is one.
    Page,
}
/// What a printer's page is like.
#[derive(Clone, Copy)]
struct Sheet {
    dpi: i32,
    pixels: Point,
    millimetres: Point,
}
/// How a program's numbers become pixels.
#[derive(Clone, Copy)]
struct Map {
    mode: u32,
    window: Point,
    window_size: Point,
    view: Point,
    view_size: Point,
}
#[derive(Clone)]
pub struct Dc {
    target: Target,
    pub window: Word,
    /// Of a printer, or like one.
    sheet: Option<Sheet>,
    /// Where its (0, 0) is in the picture, and what may be drawn on there.
    origin: Point,
    visible: Region,
    clip: Option<Region>,
    pen: Word,
    brush: Word,
    font: Word,
    bitmap: Word,
    palette: Word,
    text: u32,
    back: u32,
    opaque: bool,
    rop2: u32,
    align: u32,
    winding: bool,
    stretch: u32,
    map: Map,
    at: Point,
    brush_at: Point,
    extra: i32,
    spread: (i32, i32),
    dc_colours: (u32, u32),
    path: Path,
    saved: Vec<Dc>,
}
/// Lines a program collects before it draws them, in pixels from where the DC
/// begins (ADR-0576).
#[derive(Clone, Default)]
struct Path {
    /// Between BeginPath and EndPath: what is drawn goes here.
    open: bool,
    /// EndPath was there, so that it can be used.
    ready: bool,
    figures: Vec<(Vec<Point>, bool)>,
    /// The next line does not go on where the last one ended.
    apart: bool,
}

pub struct Surface {
    pub picture: Picture,
    pub changed: Place,
}
struct Gdi {
    last: Word,
    objects: BTreeMap<Word, Object>,
    surfaces: BTreeMap<Word, Surface>,
}
static GDI: Global<Gdi> = Global::new(Gdi { last: FIRST, objects: BTreeMap::new(), surfaces: BTreeMap::new() });
const FIRST: Word = 0x2000_0000;
/// Windows' own: `STOCK + n` for GetStockObject(n), and brushes of the
/// system's colours, which can also be written as the colour's number and 1.
const STOCK: Word = 0x1f00_0000;
const COLOURS: Word = 0x1e00_0000;

const WHITE_BRUSH: Word = STOCK;
const BLACK_PEN: Word = STOCK + 7;
const SYSTEM_FONT: Word = STOCK + 13;
const STOCK_PALETTE: Word = STOCK + 15;
pub const GUI_FONT: Word = STOCK + 17;
const DC_BRUSH: Word = STOCK + 18;
const DC_PEN: Word = STOCK + 19;
const STOCK_BITMAP: Word = STOCK + 21;

/// GetSysColor, by COLOR_*.
pub static SYSTEM: [u32; 31] = [
    0xc8c8c8, 0x000000, 0xd1b499, 0xdbcdbf, 0xf0f0f0, 0xffffff, 0x646464, 0x000000, 0x000000, 0x000000, 0xb4b4b4, 0xfcf7f4, 0xababab, 0xd77800,
    0xffffff, 0xf0f0f0, 0xa0a0a0, 0x6d6d6d, 0x000000, 0x000000, 0xffffff, 0x696969, 0xe3e3e3, 0x000000, 0xe1ffff, 0xffffff, 0xcc6600, 0xead1b9,
    0xf2e4d7, 0xd77800, 0xf0f0f0,
];
pub const fn system_brush(n: usize) -> Word {
    COLOURS + n as Word
}

/// The one family there is.
pub const FAMILY: &str = "Noto Sans";
fn face(name: &str) -> [u16; 32] {
    let mut face = [0; 32];
    face[..31].iter_mut().zip(name.encode_utf16()).for_each(|(to, unit)| *to = unit);
    face
}
fn stock(handle: Word) -> Option<Object> {
    if let Some(colour) = handle.checked_sub(COLOURS).and_then(|n| SYSTEM.get(n as usize)) {
        return Some(Object::Brush(Fill::Solid(self::colour(*colour))));
    }
    let pen = |style, colour| Some(Object::Pen(Pen { style, width: 1, colour }));
    let brush = |colour| Some(Object::Brush(Fill::Solid(colour)));
    let font = |height, pitch, weight, name| Some(Object::Font(Font { height, pitch, weight, charset: 162, face: face(name), ..Font::default() }));
    match handle.checked_sub(STOCK)? {
        0 => brush(0xff_ffff),
        1 => brush(0xc0_c0c0),
        2 => brush(0x80_8080),
        3 => brush(0x40_4040),
        4 => brush(0),
        5 => Some(Object::Brush(Fill::None)),
        6 => pen(0, 0xff_ffff),
        7 => pen(0, 0),
        8 => pen(5, 0),
        10 | 11 | 16 => font(-13, 0x31, 400, "Courier New"),
        12 => font(-12, 0x22, 400, "Arial"),
        13 => font(-13, 0x22, 700, "System"),
        14 => font(-13, 0x22, 400, "System"),
        15 => Some(Object::Palette(PALETTE.to_vec())),
        17 => font(-11, 0x22, 400, "MS Shell Dlg"),
        18 => brush(0xff_ffff),
        19 => pen(0, 0),
        21 => Some(Object::Bitmap(Bitmap { mono: true, bits: Bits::Ours(Picture { width: 1, height: 1, pixels: vec![0] }) })),
        _ => None,
    }
}

impl Gdi {
    fn add(&mut self, object: Object) -> Word {
        self.last += 4;
        self.objects.insert(self.last, object);
        self.last
    }
    fn dc(&mut self, dc: Word) -> Option<&mut Dc> {
        match self.objects.get_mut(&dc) {
            Some(Object::Dc(dc)) => Some(dc),
            _ => None,
        }
    }
    fn pen(&self, dc: &Dc) -> Pen {
        if dc.pen == DC_PEN {
            return Pen { style: 0, width: 1, colour: dc.dc_colours.1 };
        }
        match self.objects.get(&dc.pen) {
            Some(Object::Pen(pen)) => *pen,
            _ => match stock(dc.pen) {
                Some(Object::Pen(pen)) => pen,
                _ => Pen { style: 0, width: 1, colour: 0 },
            },
        }
    }
    /// A brush by its handle, or by the number of a colour of the system's.
    fn brush(&self, brush: Word, dc: &Dc) -> Fill {
        let brush = if (1..=31).contains(&brush) { COLOURS + brush - 1 } else { brush };
        if brush == DC_BRUSH {
            return Fill::Solid(dc.dc_colours.0);
        }
        match self.objects.get(&brush) {
            Some(Object::Brush(fill)) => fill.clone(),
            _ => match stock(brush) {
                Some(Object::Brush(fill)) => fill,
                _ => Fill::None,
            },
        }
    }
    fn font(&self, font: Word) -> Font {
        match self.objects.get(&font) {
            Some(Object::Font(font)) => *font,
            _ => match stock(font).or_else(|| stock(SYSTEM_FONT)) {
                Some(Object::Font(font)) => font,
                _ => Font::default(),
            },
        }
    }
    fn region(&self, region: Word) -> Option<&Region> {
        match self.objects.get(&region) {
            Some(Object::Region(region)) => Some(region),
            _ => None,
        }
    }
    fn target_bounds(&self, dc: &Dc) -> Place {
        match dc.target {
            Target::Page => {
                let size = dc.sheet.map_or((1, 1), |sheet| sheet.pixels);
                Place::new(0, 0, size.0, size.1)
            }
            Target::Screen => Place::default(),
            Target::Window(window) => self.surfaces.get(&window).map_or(Place::default(), |s| s.picture.bounds()),
            Target::Memory => match self.objects.get(&dc.bitmap) {
                Some(Object::Bitmap(bitmap)) => bitmap.bounds(),
                _ => Place::new(0, 0, 1, 1),
            },
        }
    }
    /// What can be drawn on, counted as the picture's pixels.
    fn free(&self, dc: &Dc) -> Region {
        let visible = match dc.target {
            Target::Window(_) => dc.visible.within(&self.target_bounds(dc)),
            _ => Region::of(self.target_bounds(dc)),
        };
        match &dc.clip {
            Some(clip) => visible.common(&clip.moved(dc.origin.0, dc.origin.1)),
            None => visible,
        }
    }
}

/// Draw with a device context: what `draw` returns is where it drew at most,
/// in its own pixels. False if it cannot be drawn on.
fn paint(hdc: Word, draws: impl FnOnce(&mut Painter<'_>, &Dc) -> Place) -> bool {
    paint_as(hdc, None, draws)
}
fn paint_as(hdc: Word, code: Option<u8>, draws: impl FnOnce(&mut Painter<'_>, &Dc) -> Place) -> bool {
    let mut gdi = GDI.get();
    let gdi = &mut *gdi;
    let Some(dc) = gdi.dc(hdc).map(|dc| Dc { saved: Vec::new(), ..dc.clone() }) else { return false };
    let clip = gdi.free(&dc);
    let code = code.unwrap_or(draw::mode(dc.rop2));
    match dc.target {
        Target::Screen => false,
        Target::Window(window) => {
            let Some(surface) = gdi.surfaces.get_mut(&window) else { return false };
            let area = draws(&mut Painter { on: &mut surface.picture, clip: &clip, code }, &dc);
            let area = area.moved(dc.origin.0, dc.origin.1).common(&clip.bounds());
            surface.changed = surface.changed.around(&area);
            true
        }
        Target::Memory | Target::Page => {
            let Some(Object::Bitmap(bitmap)) = gdi.objects.get_mut(&dc.bitmap) else { return dc.bitmap == STOCK_BITMAP };
            draws(&mut Painter { on: bitmap, clip: &clip, code }, &dc);
            true
        }
    }
}

impl Map {
    const PLAIN: Self = Self { mode: 1, window: (0, 0), window_size: (1, 1), view: (0, 0), view_size: (1, 1) };
    fn scale(v: i32, by: i32, per: i32) -> i32 {
        if by == per {
            return v;
        }
        let (v, per) = (i64::from(v) * i64::from(by), i64::from(per));
        ((2 * v + per.abs()).div_euclid(2 * per.abs()) * per.signum()) as i32
    }
    fn size(&self, (x, y): Point) -> Point {
        (Self::scale(x, self.view_size.0, self.window_size.0), Self::scale(y, self.view_size.1, self.window_size.1))
    }
    fn point(&self, (x, y): Point) -> Point {
        let (x, y) = self.size((x.wrapping_sub(self.window.0), y.wrapping_sub(self.window.1)));
        (x.saturating_add(self.view.0), y.saturating_add(self.view.1))
    }
    fn back(&self, (x, y): Point) -> Point {
        (
            Self::scale(x - self.view.0, self.window_size.0, self.view_size.0) + self.window.0,
            Self::scale(y - self.view.1, self.window_size.1, self.view_size.1) + self.window.1,
        )
    }
    fn back_size(&self, (x, y): Point) -> Point {
        (Self::scale(x, self.window_size.0, self.view_size.0).abs(), Self::scale(y, self.window_size.1, self.view_size.1).abs())
    }
}
impl Dc {
    fn new(target: Target) -> Self {
        Self {
            target,
            window: 0,
            sheet: None,
            origin: (0, 0),
            visible: Region::none(),
            clip: None,
            pen: BLACK_PEN,
            brush: WHITE_BRUSH,
            font: SYSTEM_FONT,
            bitmap: if matches!(target, Target::Memory | Target::Page) { STOCK_BITMAP } else { 0 },
            palette: STOCK_PALETTE,
            text: 0,
            back: 0xff_ffff,
            opaque: true,
            rop2: 13,
            align: 0,
            winding: false,
            stretch: 1,
            map: Map::PLAIN,
            at: (0, 0),
            brush_at: (0, 0),
            extra: 0,
            spread: (0, 0),
            dc_colours: (0xff_ffff, 0),
            path: Path::default(),
            saved: Vec::new(),
        }
    }
    /// A program's point as a pixel of the picture.
    fn pixel(&self, at: Point) -> Point {
        let (x, y) = self.map.point(at);
        (x.saturating_add(self.origin.0), y.saturating_add(self.origin.1))
    }
    fn place(&self, left: i32, top: i32, right: i32, bottom: i32) -> Place {
        let ((left, top), (right, bottom)) = (self.pixel((left, top)), self.pixel((right, bottom)));
        Place::new(left, top, right, bottom)
    }
    /// An area of the picture as `paint` wants it.
    fn drawn(&self, area: Place) -> Place {
        area.moved(-self.origin.0, -self.origin.1)
    }
    fn look(&self, font: &Font) -> Look {
        let height = self.map.size((0, font.height)).1;
        let height = if height == 0 && font.height != 0 { font.height.signum() } else { height };
        let asked = if font.height < 0 { height.abs() } else { height.abs() };
        let em = match font.height {
            0 => 12,
            ..0 => asked,
            _ => font::em_for_line(asked.min(2000)),
        };
        let name: alloc::string::String = char::decode_utf16(font.face.iter().copied().take_while(|&u| u != 0)).map(|c| c.unwrap_or(' ').to_ascii_lowercase()).collect();
        let fixed = font.pitch & 3 == 1
            || ["courier", "consolas", "lucida console", "fixedsys", "terminal", "cascadia", "monospace", "dejavu sans mono"].iter().any(|n| name.starts_with(n));
        Look { em: em.clamp(1, 2000) as u16, bold: font.weight >= 600, slanted: font.italic != 0, fixed }
    }
}

// What `window` does with pictures of windows.

/// The picture of an outermost window, of a new size; what fits of the old
/// one stays.
pub fn set_surface(window: Word, width: i32, height: i32) -> bool {
    let Some(mut picture) = Picture::new(width.max(1), height.max(1)) else { return false };
    let mut gdi = GDI.get();
    if let Some(old) = gdi.surfaces.get(&window) {
        let both = old.picture.bounds().common(&picture.bounds());
        for y in 0..both.bottom {
            for x in 0..both.right {
                picture.set(x, y, old.picture.get(x, y));
            }
        }
    }
    let changed = picture.bounds();
    gdi.surfaces.insert(window, Surface { picture, changed });
    true
}
pub fn drop_surface(window: Word) {
    GDI.get().surfaces.remove(&window);
}
/// Something was drawn there that is not shown.
pub fn is_changed(window: Word) -> bool {
    with_surface(window, |surface| !surface.changed.is_empty()).unwrap_or(false)
}
pub fn with_surface<R>(window: Word, f: impl FnOnce(&mut Surface) -> R) -> Option<R> {
    GDI.get().surfaces.get_mut(&window).map(f)
}
/// Where a window's device context draws: the picture it is in, its (0, 0)
/// there, and what is seen of it.
pub struct Where {
    pub surface: Word,
    pub origin: Point,
    pub visible: Region,
}
pub fn window_dc(window: Word, to: Option<Where>) -> Word {
    let mut dc = Dc::new(Target::Screen);
    dc.window = window;
    let hdc = GDI.get().add(Object::Dc(Box::new(dc)));
    place_dc(hdc, to);
    hdc
}
/// A part of a picture over a place in pixels, whatever the program's units are.
pub fn paint_picture(hdc: Word, to: Place, from: &Picture, part: Place) -> bool {
    paint_as(hdc, Some(COPY_SOURCE), |p, dc| {
        p.picture(to.moved(dc.origin.0, dc.origin.1), from, part, &Brush::None, &|colour, _| Some(colour));
        to
    })
}
/// The same device context after its window moved, or for painting.
pub fn place_dc(hdc: Word, to: Option<Where>) {
    if let Some(dc) = GDI.get().dc(hdc) {
        dc.target = Target::Screen;
        if let Some(to) = to {
            dc.target = Target::Window(to.surface);
            (dc.origin, dc.visible) = (to.origin, to.visible);
        }
    }
}
pub fn dc_window(hdc: Word) -> Option<Word> {
    GDI.get().dc(hdc).map(|dc| dc.window)
}
pub fn end_dc(hdc: Word) -> bool {
    let mut gdi = GDI.get();
    if gdi.dc(hdc).is_none() {
        return false;
    }
    gdi.objects.remove(&hdc);
    true
}
/// Move what a window shows; what is seen of it for that is `within`. Returns
/// the area whose pixels did not come along.
pub fn scroll(surface: Word, within: &Region, from: Place, by: Point) -> Region {
    let mut gdi = GDI.get();
    let Some(surface) = gdi.surfaces.get_mut(&surface) else { return Region::none() };
    let to = from.moved(by.0, by.1);
    let Some(mut kept) = Picture::new(from.width().max(1), from.height().max(1)) else { return within.within(&from.around(&to)) };
    let seen = within.within(&from);
    for p in &seen.places {
        for y in p.top..p.bottom {
            for x in p.left..p.right {
                kept.set(x - from.left, y - from.top, surface.picture.get(x, y));
            }
        }
    }
    let good = seen.moved(by.0, by.1).common(within);
    for p in &good.places {
        for y in p.top..p.bottom {
            for x in p.left..p.right {
                surface.picture.set(x, y, kept.get(x - to.left, y - to.top));
            }
        }
    }
    surface.changed = surface.changed.around(&good.bounds());
    within.within(&from.around(&to)).less(&good)
}
pub fn region_copy(region: Word) -> Option<Region> {
    GDI.get().region(region).cloned()
}
pub fn set_region(region: Word, to: Region) -> bool {
    match GDI.get().objects.get_mut(&region) {
        Some(Object::Region(region)) => {
            *region = to;
            true
        }
        _ => false,
    }
}
pub fn new_region(region: Region) -> Word {
    GDI.get().add(Object::Region(region))
}
/// A picture for icons and the like: a copy of the bitmap's pixels.
pub fn bitmap_copy(bitmap: Word) -> Option<(Picture, bool)> {
    let gdi = GDI.get();
    let Some(Object::Bitmap(bitmap)) = gdi.objects.get(&bitmap) else { return None };
    let (width, height) = bitmap.size();
    let mut picture = Picture::new(width, height)?;
    (0..height).for_each(|y| (0..width).for_each(|x| picture.set(x, y, bitmap.get(x, y))));
    Some((picture, bitmap.mono))
}
pub fn new_bitmap(picture: Picture, mono: bool) -> Word {
    GDI.get().add(Object::Bitmap(Bitmap { mono, bits: Bits::Ours(picture) }))
}
/// A picture whose highest byte says how much of each pixel is seen, over a
/// place in the device context's units.
pub fn draw_sign(hdc: Word, to: Place, picture: &Picture, inverts: &[bool]) -> bool {
    paint_as(hdc, Some(COPY_SOURCE), |p, dc| {
        let place = dc.place(to.left, to.top, to.right, to.bottom);
        // Numbered, so that what is inverted is known at any size.
        let numbers = Picture { width: picture.width, height: picture.height, pixels: (0..picture.pixels.len() as u32).collect() };
        p.picture(place, &numbers, picture.bounds(), &Brush::None, &|n, there| {
            let pixel = picture.pixels[n as usize];
            match pixel >> 24 {
                0 if inverts.get(n as usize) == Some(&true) => Some(there ^ pixel & 0xff_ffff),
                0 => None,
                255 => Some(pixel & 0xff_ffff),
                cover => Some(draw::mixed(pixel, there, cover)),
            }
        });
        dc.drawn(place)
    })
}

// Objects.

pub extern "win64" fn stock_object(n: i32) -> Word {
    if stock(STOCK + n as u32 as Word).is_some() { STOCK + n as Word } else { 0 }
}
pub extern "win64" fn create_pen(style: u32, width: i32, colour: u32) -> Word {
    GDI.get().add(Object::Pen(Pen { style: style & 0xf, width: width.abs(), colour: self::colour(colour) }))
}
pub extern "win64" fn create_pen_indirect(from: *const u32) -> Word {
    create_pen(get(from), get(from.wrapping_add(1)) as i32, get(from.wrapping_add(3)))
}
/// Its brush is only asked for its colour.
pub extern "win64" fn ext_create_pen(style: u32, width: u32, brush: *const u32, _count: u32, _dashes: *const u32) -> Word {
    let style = if style & 0xf == 8 { 2 } else { style };
    create_pen(style, width as i32, get(brush.wrapping_add(1)))
}
fn add_brush(fill: Fill) -> Word {
    GDI.get().add(Object::Brush(fill))
}
pub extern "win64" fn solid_brush(colour: u32) -> Word {
    add_brush(Fill::Solid(self::colour(colour)))
}
pub extern "win64" fn hatch_brush(style: u32, colour: u32) -> Word {
    if style > 5 { 0 } else { add_brush(Fill::Hatch(style, self::colour(colour))) }
}
pub extern "win64" fn pattern_brush(bitmap: Word) -> Word {
    match bitmap_copy(bitmap) {
        Some((picture, mono)) => add_brush(Fill::Pattern(picture, mono)),
        None => 0,
    }
}
pub extern "win64" fn dib_brush(from: *const u8, usage: u32) -> Word {
    match packed_dib(from, usage) {
        Some((layout, bits)) => layout.picture(bytes(bits, layout.bytes())).map_or(0, |p| add_brush(Fill::Pattern(p, false))),
        None => 0,
    }
}
pub extern "win64" fn brush_indirect(from: *const u32) -> Word {
    let hatch = get(from.wrapping_add(2).cast::<Word>());
    match get(from) {
        0 => solid_brush(get(from.wrapping_add(1))),
        1 => add_brush(Fill::None),
        2 => hatch_brush(hatch as u32, get(from.wrapping_add(1))),
        3 => pattern_brush(hatch),
        5 | 6 => dib_brush(hatch as *const u8, get(from.wrapping_add(1))),
        _ => 0,
    }
}
pub fn new_font(font: Font) -> Word {
    GDI.get().add(Object::Font(font))
}
pub extern "win64" fn font_indirect_w(from: *const Font) -> Word {
    new_font(get(from))
}
pub fn read_font_a(from: *const u8) -> Font {
    let mut font = Font::default();
    // The same up to the name.
    room((&raw mut font).cast(), 28).copy_from_slice(bytes(from, 28));
    font.face = face(&alloc::string::String::from_utf8_lossy(bytes(from.wrapping_add(28), crate::raw::length(from.wrapping_add(28), 32))));
    font
}
pub extern "win64" fn font_indirect_a(from: *const u8) -> Word {
    new_font(read_font_a(from))
}
#[allow(clippy::too_many_arguments)]
fn create_font(
    height: i32, width: i32, escapement: i32, orientation: i32, weight: i32, italic: u32, underline: u32, strike: u32, charset: u32, out: u32,
    clip: u32, quality: u32, pitch: u32, name: &str,
) -> Word {
    new_font(Font {
        height,
        width,
        angle: [escapement, orientation],
        weight,
        italic: italic as u8,
        underline: underline as u8,
        strike: strike as u8,
        charset: charset as u8,
        precision: [out as u8, clip as u8, quality as u8],
        pitch: pitch as u8,
        face: face(name),
    })
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_font_a(
    height: i32, width: i32, escapement: i32, orientation: i32, weight: i32, italic: u32, underline: u32, strike: u32, charset: u32, out: u32,
    clip: u32, quality: u32, pitch: u32, name: *const u8,
) -> Word {
    create_font(height, width, escapement, orientation, weight, italic, underline, strike, charset, out, clip, quality, pitch, &text::narrow(name))
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_font_w(
    height: i32, width: i32, escapement: i32, orientation: i32, weight: i32, italic: u32, underline: u32, strike: u32, charset: u32, out: u32,
    clip: u32, quality: u32, pitch: u32, name: *const u16,
) -> Word {
    create_font(height, width, escapement, orientation, weight, italic, underline, strike, charset, out, clip, quality, pitch, &text::wide(name))
}

pub extern "win64" fn delete_object(object: Word) -> u32 {
    let mut gdi = GDI.get();
    let selected = gdi.objects.values().any(|o| matches!(o, Object::Dc(dc) if dc.bitmap == object));
    match gdi.objects.get(&object) {
        Some(Object::Dc(_)) | None => (stock(object).is_some()).into(),
        Some(Object::Bitmap(_)) if selected => 0,
        Some(_) => {
            let gone = gdi.objects.remove(&object);
            drop(gdi);
            if let Some(Object::Bitmap(Bitmap { bits: Bits::Program(section), .. })) = gone
                && section.ours
            {
                memory::give(section.at as Word);
            }
            1
        }
    }
}
/// OBJ_*
pub extern "win64" fn object_type(object: Word) -> u32 {
    let kind = |object: &Object| match object {
        Object::Pen(_) => 1,
        Object::Brush(_) => 2,
        Object::Dc(dc) => if dc.target == Target::Memory { 10 } else { 3 },
        Object::Palette(_) => 5,
        Object::Font(_) => 6,
        Object::Bitmap(_) => 7,
        Object::Region(_) => 8,
    };
    GDI.get().objects.get(&object).map(kind).or_else(|| stock(object).map(|o| kind(&o))).unwrap_or(0)
}
pub extern "win64" fn select_object(hdc: Word, object: Word) -> Word {
    let kind = object_type(object);
    let mut gdi = GDI.get();
    if kind == 8 {
        let region = gdi.region(object).cloned();
        let Some(dc) = gdi.dc(hdc) else { return 0 };
        let shape = region.as_ref().map_or(1, shape_of);
        dc.clip = region;
        return shape.into();
    }
    let busy = kind == 7 && object != STOCK_BITMAP && gdi.objects.iter().any(|(&h, o)| h != hdc && matches!(o, Object::Dc(dc) if dc.bitmap == object));
    let Some(dc) = gdi.dc(hdc) else { return 0 };
    let place = match kind {
        1 => &mut dc.pen,
        2 => &mut dc.brush,
        6 => &mut dc.font,
        7 if dc.target == Target::Memory && !busy => &mut dc.bitmap,
        _ => return 0,
    };
    mem::replace(place, object)
}
pub extern "win64" fn current_object(hdc: Word, kind: u32) -> Word {
    let mut gdi = GDI.get();
    let Some(dc) = gdi.dc(hdc) else { return 0 };
    match kind {
        1 => dc.pen,
        2 => dc.brush,
        5 => dc.palette,
        6 => dc.font,
        7 => dc.bitmap,
        _ => 0,
    }
}
fn object_bytes(object: Word, narrow: bool) -> Option<Vec<u8>> {
    let mut gdi = GDI.get();
    let own = stock(object);
    let object = gdi.objects.get_mut(&object).or(None);
    let object: &Object = match (&object, &own) {
        (Some(object), _) => object,
        (None, Some(object)) => object,
        _ => return None,
    };
    let mut to = Vec::new();
    let mut word = |v: u32| to.extend(v.to_le_bytes());
    match object {
        Object::Pen(pen) => [pen.style, pen.width as u32, 0, colour(pen.colour)].into_iter().for_each(word),
        Object::Brush(fill) => {
            let (style, value, hatch) = match fill {
                Fill::None => (1, 0, 0),
                Fill::Solid(c) => (0, colour(*c), 0),
                Fill::Hatch(style, c) => (2, colour(*c), *style),
                Fill::Pattern(..) => (3, 0, 0),
            };
            [style, value, hatch, 0].into_iter().for_each(word);
        }
        Object::Font(font) => {
            to.extend(bytes(core::ptr::from_ref(font).cast(), if narrow { 28 } else { 92 }));
            if narrow {
                let name = text::wide(font.face.as_ptr());
                to.extend(name.bytes().chain(core::iter::repeat(0)).take(32));
            }
        }
        Object::Bitmap(bitmap) => {
            let (width, height) = bitmap.size();
            let (bits, stride, at) = match &bitmap.bits {
                Bits::Ours(_) if bitmap.mono => (1, (width as u32).div_ceil(16) * 2, 0),
                Bits::Ours(_) => (32, width as u32 * 4, 0),
                Bits::Program(s) => (s.layout.bits, s.layout.stride as u32, s.at as Word),
            };
            [0, width as u32, height as u32, stride, 1 | bits << 16].into_iter().for_each(&mut word);
            // The address is where one belongs.
            let (gap, at) = (either(4, 0), at.to_le_bytes());
            (0..gap).step_by(4).for_each(|_| word(0));
            at.chunks_exact(4).for_each(|part| word(u32::from_le_bytes([part[0], part[1], part[2], part[3]])));
            if let Bits::Program(s) = &bitmap.bits {
                let masks = if s.layout.bits == 16 || s.layout.bits == 32 { s.layout.masks } else { [0; 3] };
                let plain = matches!(masks, [0xff_0000, 0xff00, 0xff] | [0x7c00, 0x3e0, 0x1f] | [0, 0, 0]);
                let tall = if s.layout.bottom_up { height } else { -height };
                let head = [40, width as u32, tall as u32, 1 | bits << 16, if plain { 0 } else { 3 }, s.layout.bytes() as u32, 0, 0, 0, 0];
                head.into_iter().chain(masks).chain([0; either(5, 2)]).for_each(word);
            }
        }
        Object::Palette(colours) => to.extend((colours.len() as u16).to_le_bytes()),
        Object::Region(_) | Object::Dc(_) => return None,
    }
    Some(to)
}
fn get_object(object: Word, size: i32, to: *mut u8, narrow: bool) -> i32 {
    let Some(all) = object_bytes(object, narrow) else { return 0 };
    if to.is_null() {
        return all.len() as i32;
    }
    // Of a DIB section either all or the bitmap in it.
    let count = if all.len() == either(104, 84) && size < either(104, 84) as i32 { either(32, 24) } else { all.len() }.min(size.max(0) as usize);
    room(to, count).copy_from_slice(&all[..count]);
    count as i32
}
pub extern "win64" fn get_object_a(object: Word, size: i32, to: *mut u8) -> i32 {
    get_object(object, size, to, true)
}
pub extern "win64" fn get_object_w(object: Word, size: i32, to: *mut u8) -> i32 {
    get_object(object, size, to, false)
}

// Device contexts.

pub extern "win64" fn compatible_dc(hdc: Word) -> Word {
    let mut gdi = GDI.get();
    let sheet = match gdi.dc(hdc) {
        Some(dc) => dc.sheet,
        None if hdc == 0 => None,
        None => return 0,
    };
    gdi.add(Object::Dc(Box::new(Dc { sheet, ..Dc::new(Target::Memory) })))
}
/// The page as this mode has it.
fn sheet_of(mode: &Mode) -> Sheet {
    Sheet { dpi: mode.dpi.into(), pixels: mode.pixels(), millimetres: mode.millimetres() }
}
/// A printer's device context, without a page yet.
pub fn paper_dc(mode: &Mode) -> Word {
    let dc = Dc { sheet: Some(sheet_of(mode)), ..Dc::new(Target::Page) };
    GDI.get().add(Object::Dc(Box::new(dc)))
}
/// Its next page is of another kind.
pub fn set_paper(hdc: Word, mode: &Mode) -> bool {
    change(hdc, false, |dc| {
        dc.sheet = Some(sheet_of(mode));
        true
    })
}
/// A white page to draw on. False if there is no memory for it.
pub fn begin_page(hdc: Word) -> bool {
    drop(end_page(hdc));
    let Some((wide, high)) = change(hdc, None, |dc| dc.sheet.map(|sheet| sheet.pixels)) else { return false };
    let Some(mut picture) = Picture::new(wide, high) else { return false };
    picture.pixels.fill(0xff_ffff);
    let bitmap = new_bitmap(picture, false);
    change(hdc, false, |dc| {
        dc.bitmap = bitmap;
        true
    })
}
/// What was drawn on it.
pub fn end_page(hdc: Word) -> Option<Picture> {
    let mut gdi = GDI.get();
    let dc = gdi.dc(hdc).filter(|dc| dc.target == Target::Page)?;
    let bitmap = mem::replace(&mut dc.bitmap, STOCK_BITMAP);
    match gdi.objects.remove(&bitmap)? {
        Object::Bitmap(Bitmap { bits: Bits::Ours(picture), .. }) => Some(picture),
        _ => None,
    }
}
pub extern "win64" fn delete_dc(hdc: Word) -> u32 {
    crate::print::forget(hdc);
    end_dc(hdc).into()
}
pub extern "win64" fn save_dc(hdc: Word) -> i32 {
    let mut gdi = GDI.get();
    let Some(dc) = gdi.dc(hdc) else { return 0 };
    let copy = Dc { saved: Vec::new(), ..dc.clone() };
    dc.saved.push(copy);
    dc.saved.len() as i32
}
pub extern "win64" fn restore_dc(hdc: Word, to: i32) -> u32 {
    let mut gdi = GDI.get();
    let Some(dc) = gdi.dc(hdc) else { return 0 };
    let n = if to < 0 { dc.saved.len() as i32 + to } else { to - 1 };
    let Some(kept) = usize::try_from(n).ok().and_then(|n| dc.saved.get(n)).cloned() else { return 0 };
    let mut saved = mem::take(&mut dc.saved);
    saved.truncate(n as usize);
    // Where it draws is not the program's to put back.
    *dc = Dc { saved, target: dc.target, origin: dc.origin, visible: mem::take(&mut dc.visible), ..kept };
    1
}
pub extern "win64" fn device_caps(hdc: Word, what: i32) -> i32 {
    let Some(sheet) = GDI.get().dc(hdc).map(|dc| dc.sheet) else { return 0 };
    if let Some(sheet) = sheet {
        // A raster printer, and its page with nothing it can't print on.
        match what {
            2 => return 2,
            4 => return sheet.millimetres.0,
            6 => return sheet.millimetres.1,
            8 | 110 => return sheet.pixels.0,
            10 | 111 => return sheet.pixels.1,
            88 | 90 => return sheet.dpi,
            112..=118 => return 0,
            _ => {}
        }
    }
    match what {
        // Version, a raster display, its size in millimetres and pixels.
        0 => 0x4000,
        2 => 1,
        4 => screen().0 * 254 / 960,
        6 => screen().1 * 254 / 960,
        8 | 118 => screen().0,
        10 | 117 => screen().1,
        12 => 32,
        14 => 1,
        // Pens, brushes and colours: any.
        16 | 18 | 24 => -1,
        // What it does of itself.
        28 | 30 | 32 => 0x1ff,
        34 => 0x7fff,
        36 => 1,
        38 => 0x7e99,
        40 | 42 => 36,
        44 => 51,
        88 | 90 => 96,
        104 => 0,
        108 => 24,
        116 => 60,
        _ => 0,
    }
}

/// Read or change one thing of a device context.
fn change<R>(hdc: Word, wrong: R, f: impl FnOnce(&mut Dc) -> R) -> R {
    match GDI.get().dc(hdc) {
        Some(dc) => f(dc),
        None => wrong,
    }
}
macro_rules! setting {
    ($set:ident, $get:ident, $field:ident, $kind:ty, $valid:expr) => {
        pub extern "win64" fn $set(hdc: Word, to: $kind) -> $kind {
            let valid: fn($kind) -> bool = $valid;
            if !valid(to) { return 0 }
            change(hdc, 0, |dc| mem::replace(&mut dc.$field, to))
        }
        pub extern "win64" fn $get(hdc: Word) -> $kind {
            change(hdc, 0, |dc| dc.$field)
        }
    };
}
setting!(set_rop2, get_rop2, rop2, u32, |v| (1..=16).contains(&v));
setting!(set_text_align, get_text_align, align, u32, |_| true);
setting!(set_stretch_mode, get_stretch_mode, stretch, u32, |v| (1..=4).contains(&v));
setting!(set_extra, get_extra, extra, i32, |_| true);
const NO_COLOUR: u32 = u32::MAX;
pub extern "win64" fn set_text_colour(hdc: Word, to: u32) -> u32 {
    change(hdc, NO_COLOUR, |dc| colour(mem::replace(&mut dc.text, colour(to))))
}
pub extern "win64" fn get_text_colour(hdc: Word) -> u32 {
    change(hdc, NO_COLOUR, |dc| colour(dc.text))
}
pub extern "win64" fn set_back_colour(hdc: Word, to: u32) -> u32 {
    change(hdc, NO_COLOUR, |dc| colour(mem::replace(&mut dc.back, colour(to))))
}
pub extern "win64" fn get_back_colour(hdc: Word) -> u32 {
    change(hdc, NO_COLOUR, |dc| colour(dc.back))
}
pub extern "win64" fn set_dc_brush(hdc: Word, to: u32) -> u32 {
    change(hdc, NO_COLOUR, |dc| colour(mem::replace(&mut dc.dc_colours.0, colour(to))))
}
pub extern "win64" fn set_dc_pen(hdc: Word, to: u32) -> u32 {
    change(hdc, NO_COLOUR, |dc| colour(mem::replace(&mut dc.dc_colours.1, colour(to))))
}
pub extern "win64" fn set_back_mode(hdc: Word, to: u32) -> u32 {
    if !(1..=2).contains(&to) {
        return 0;
    }
    change(hdc, 0, |dc| 1 + u32::from(mem::replace(&mut dc.opaque, to == 2)))
}
pub extern "win64" fn get_back_mode(hdc: Word) -> u32 {
    change(hdc, 0, |dc| 1 + u32::from(dc.opaque))
}
pub extern "win64" fn set_fill_mode(hdc: Word, to: u32) -> u32 {
    if !(1..=2).contains(&to) {
        return 0;
    }
    change(hdc, 0, |dc| 1 + u32::from(mem::replace(&mut dc.winding, to == 2)))
}
pub extern "win64" fn get_fill_mode(hdc: Word) -> u32 {
    change(hdc, 0, |dc| 1 + u32::from(dc.winding))
}
pub extern "win64" fn nearest_colour(hdc: Word, colour: u32) -> u32 {
    change(hdc, NO_COLOUR, |_| colour & 0xff_ffff)
}
pub extern "win64" fn set_justification(hdc: Word, extra: i32, breaks: i32) -> u32 {
    change(hdc, 0, |dc| {
        dc.spread = (dc.map.size((extra, 0)).0, breaks);
        1
    })
}

// How numbers become pixels.

pub extern "win64" fn set_map_mode(hdc: Word, mode: u32) -> u32 {
    let dpi = change(hdc, 96, |dc| dc.sheet.map_or(96, |sheet| sheet.dpi));
    // Ten thousandths of an inch, or thousandths of a millimetre, per pixel.
    let inch = |per: i32| ((per, per), (dpi, -dpi));
    let (window, view) = match mode {
        1 => ((1, 1), (1, 1)),
        2 => inch(254),
        3 => inch(2540),
        4 => inch(100),
        5 => inch(1000),
        6 => inch(1440),
        7 => ((2540, 2540), (dpi, dpi)),
        8 => ((1, 1), (1, 1)),
        _ => return 0,
    };
    change(hdc, 0, |dc| {
        // MM_ANISOTROPIC keeps what there was.
        if mode != 8 {
            (dc.map.window_size, dc.map.view_size) = (window, view);
        }
        mem::replace(&mut dc.map.mode, mode)
    })
}
pub extern "win64" fn get_map_mode(hdc: Word) -> u32 {
    change(hdc, 0, |dc| dc.map.mode)
}
macro_rules! origin {
    ($set:ident, $get:ident, $move:ident, $field:ident) => {
        pub extern "win64" fn $set(hdc: Word, x: i32, y: i32, old: *mut Point) -> u32 {
            change(hdc, 0, |dc| {
                maybe(old, mem::replace(&mut dc.map.$field, (x, y)));
                1
            })
        }
        pub extern "win64" fn $get(hdc: Word, to: *mut Point) -> u32 {
            change(hdc, 0, |dc| {
                put(to, dc.map.$field);
                1
            })
        }
        pub extern "win64" fn $move(hdc: Word, x: i32, y: i32, old: *mut Point) -> u32 {
            change(hdc, 0, |dc| {
                let was = dc.map.$field;
                maybe(old, was);
                dc.map.$field = (was.0 + x, was.1 + y);
                1
            })
        }
    };
}
origin!(set_window_origin, get_window_origin, move_window_origin, window);
origin!(set_view_origin, get_view_origin, move_view_origin, view);
fn set_size(hdc: Word, x: i32, y: i32, old: *mut Point, which: fn(&mut Map) -> &mut Point) -> u32 {
    change(hdc, 0, |dc| {
        maybe(old, *which(&mut dc.map));
        // The other modes have sizes of their own.
        if matches!(dc.map.mode, 7 | 8) && x != 0 && y != 0 {
            *which(&mut dc.map) = (x, y);
            if dc.map.mode == 7 {
                // The same both ways: the smaller of the two.
                let map = &mut dc.map;
                let (w, v) = (map.window_size, map.view_size);
                let (across, down) = (i64::from(v.0.abs()) * i64::from(w.1.abs()), i64::from(v.1.abs()) * i64::from(w.0.abs()));
                if across > down {
                    map.view_size.0 = (down / i64::from(w.1.abs()).max(1)).max(1) as i32 * v.0.signum();
                } else {
                    map.view_size.1 = (across / i64::from(w.0.abs()).max(1)).max(1) as i32 * v.1.signum();
                }
            }
        }
        1
    })
}
pub extern "win64" fn set_window_size(hdc: Word, x: i32, y: i32, old: *mut Point) -> u32 {
    set_size(hdc, x, y, old, |map| &mut map.window_size)
}
pub extern "win64" fn set_view_size(hdc: Word, x: i32, y: i32, old: *mut Point) -> u32 {
    set_size(hdc, x, y, old, |map| &mut map.view_size)
}
pub extern "win64" fn get_window_size(hdc: Word, to: *mut Point) -> u32 {
    change(hdc, 0, |dc| {
        put(to, dc.map.window_size);
        1
    })
}
pub extern "win64" fn get_view_size(hdc: Word, to: *mut Point) -> u32 {
    change(hdc, 0, |dc| {
        put(to, dc.map.view_size);
        1
    })
}
fn each_point(hdc: Word, points: *mut Point, count: i32, f: fn(&Map, Point) -> Point) -> u32 {
    change(hdc, 0, |dc| {
        for at in (0..count.max(0) as usize).map(|n| points.wrapping_add(n)) {
            put(at, f(&dc.map, get(at)));
        }
        1
    })
}
pub extern "win64" fn to_pixels(hdc: Word, points: *mut Point, count: i32) -> u32 {
    each_point(hdc, points, count, Map::point)
}
pub extern "win64" fn from_pixels(hdc: Word, points: *mut Point, count: i32) -> u32 {
    each_point(hdc, points, count, Map::back)
}
pub extern "win64" fn set_brush_origin(hdc: Word, x: i32, y: i32, old: *mut Point) -> u32 {
    change(hdc, 0, |dc| {
        maybe(old, mem::replace(&mut dc.brush_at, (x, y)));
        1
    })
}
pub extern "win64" fn get_brush_origin(hdc: Word, to: *mut Point) -> u32 {
    change(hdc, 0, |dc| {
        put(to, dc.brush_at);
        1
    })
}
pub extern "win64" fn move_to(hdc: Word, x: i32, y: i32, old: *mut Point) -> u32 {
    change(hdc, 0, |dc| {
        maybe(old, mem::replace(&mut dc.at, (x, y)));
        dc.path.apart = true;
        1
    })
}
pub extern "win64" fn get_position(hdc: Word, to: *mut Point) -> u32 {
    change(hdc, 0, |dc| {
        put(to, dc.at);
        1
    })
}

// Areas.

const SIMPLE: u32 = 2;
/// ERROR 0, NULLREGION 1, SIMPLEREGION 2, COMPLEXREGION 3
fn shape_of(region: &Region) -> u32 {
    match region.places.len() {
        0 => 1,
        1 => SIMPLE,
        _ => 3,
    }
}
pub extern "win64" fn rect_region(left: i32, top: i32, right: i32, bottom: i32) -> Word {
    new_region(Region::of(Place::new(left, top, right, bottom).ordered()))
}
pub extern "win64" fn rect_region_indirect(place: *const Place) -> Word {
    new_region(Region::of(get(place).ordered()))
}
pub extern "win64" fn round_region(left: i32, top: i32, right: i32, bottom: i32, width: i32, height: i32) -> Word {
    let place = Place::new(left, top, right, bottom).ordered();
    new_region(Region::from_rows(|rows| draw::round_place(place, width, height, rows)))
}
pub extern "win64" fn ellipse_region(left: i32, top: i32, right: i32, bottom: i32) -> Word {
    new_region(Region::from_rows(|rows| draw::ellipse(Place::new(left, top, right, bottom).ordered(), rows)))
}
pub extern "win64" fn ellipse_region_indirect(place: *const Place) -> Word {
    let p = get(place);
    ellipse_region(p.left, p.top, p.right, p.bottom)
}
pub extern "win64" fn polygon_region(points: *const Point, count: i32, mode: u32) -> Word {
    let line = (0..count.max(0) as usize).map(|n| get(points.wrapping_add(n))).collect();
    new_region(Region::from_rows(|rows| draw::polygons(&[line], mode == 2, rows)))
}
fn combine(a: &Region, b: &Region, how: u32) -> Option<Region> {
    Some(match how {
        1 => a.common(b),
        2 => a.with(b),
        3 => a.either(b),
        4 => a.less(b),
        5 => a.clone(),
        _ => return None,
    })
}
pub extern "win64" fn combine_region(to: Word, a: Word, b: Word, how: u32) -> u32 {
    let (Some(a), b) = (region_copy(a), region_copy(b)) else { return 0 };
    if b.is_none() && how != 5 {
        return 0;
    }
    let Some(new) = combine(&a, &b.unwrap_or_default(), how) else { return 0 };
    let shape = shape_of(&new);
    if set_region(to, new) { shape } else { 0 }
}
pub extern "win64" fn equal_regions(a: Word, b: Word) -> u32 {
    match (region_copy(a), region_copy(b)) {
        (Some(a), Some(b)) => a.same(&b).into(),
        _ => 0,
    }
}
pub extern "win64" fn move_region(region: Word, x: i32, y: i32) -> u32 {
    let Some(new) = region_copy(region).map(|r| r.moved(x, y)) else { return 0 };
    let shape = shape_of(&new);
    set_region(region, new);
    shape
}
pub extern "win64" fn point_in_region(region: Word, x: i32, y: i32) -> u32 {
    region_copy(region).is_some_and(|r| r.holds(x, y)).into()
}
pub extern "win64" fn rect_in_region(region: Word, place: *const Place) -> u32 {
    region_copy(region).is_some_and(|r| !r.within(&get(place)).is_empty()).into()
}
pub extern "win64" fn region_box(region: Word, to: *mut Place) -> u32 {
    let Some(region) = region_copy(region) else { return 0 };
    put(to, region.bounds());
    shape_of(&region)
}
pub extern "win64" fn set_rect_region(region: Word, left: i32, top: i32, right: i32, bottom: i32) -> u32 {
    set_region(region, Region::of(Place::new(left, top, right, bottom).ordered())).into()
}
/// RGNDATA: its head of 32 bytes, then the places.
pub extern "win64" fn region_data(region: Word, size: u32, to: *mut u32) -> u32 {
    let Some(region) = region_copy(region) else { return 0 };
    let bytes = 32 + 16 * region.places.len() as u32;
    if to.is_null() {
        return bytes;
    }
    if size < bytes {
        return 0;
    }
    [32, 1, region.places.len() as u32, bytes - 32].into_iter().enumerate().for_each(|(n, v)| put(to.wrapping_add(n), v));
    put(to.wrapping_add(4).cast(), region.bounds());
    region.places.iter().enumerate().for_each(|(n, p)| put(to.wrapping_add(8).cast::<Place>().wrapping_add(n), *p));
    bytes
}
pub extern "win64" fn region_from_data(transform: *const u8, _count: u32, from: *const u32) -> Word {
    if !transform.is_null() || get(from) < 32 {
        return 0;
    }
    let first = from.wrapping_byte_add(get(from) as usize).cast::<Place>();
    let region = (0..get(from.wrapping_add(2)) as usize).fold(Region::none(), |r, n| r.with(&Region::of(get(first.wrapping_add(n)))));
    new_region(region)
}
pub extern "win64" fn select_clip(hdc: Word, region: Word) -> u32 {
    ext_select_clip(hdc, region, 5)
}
pub extern "win64" fn ext_select_clip(hdc: Word, region: Word, how: u32) -> u32 {
    let region = if region == 0 { None } else { Some(region_copy(region).unwrap_or_default()) };
    let mut gdi = GDI.get();
    let Some(dc) = gdi.dc(hdc) else { return 0 };
    dc.clip = match (region, how) {
        (None, 5) => None,
        (None, _) => return 0,
        (Some(region), 5) => Some(region),
        (Some(region), how) => combine(&dc.clip.clone().unwrap_or(Region::of(Place::ALL)), &region, how),
    };
    let dc = dc.clone();
    shape_of(&gdi.free(&dc))
}
fn clip_place(hdc: Word, place: Place, how: u32) -> u32 {
    let mut gdi = GDI.get();
    let Some(dc) = gdi.dc(hdc) else { return 0 };
    let ((left, top), (right, bottom)) = (dc.map.point((place.left, place.top)), dc.map.point((place.right, place.bottom)));
    let place = Region::of(Place::new(left, top, right, bottom).ordered());
    dc.clip = combine(&dc.clip.clone().unwrap_or(Region::of(Place::ALL)), &place, how);
    let dc = dc.clone();
    shape_of(&gdi.free(&dc))
}
pub extern "win64" fn clip_to(hdc: Word, left: i32, top: i32, right: i32, bottom: i32) -> u32 {
    clip_place(hdc, Place::new(left, top, right, bottom), 1)
}
pub extern "win64" fn clip_out(hdc: Word, left: i32, top: i32, right: i32, bottom: i32) -> u32 {
    clip_place(hdc, Place::new(left, top, right, bottom), 4)
}
pub extern "win64" fn move_clip(hdc: Word, x: i32, y: i32) -> u32 {
    change(hdc, 0, |dc| {
        dc.clip = dc.clip.take().map(|c| c.moved(x, y));
        dc.clip.as_ref().map_or(SIMPLE, shape_of)
    })
}
fn free_part(hdc: Word) -> Option<(Region, Map)> {
    let mut gdi = GDI.get();
    let dc = gdi.dc(hdc)?.clone();
    if dc.target == Target::Screen {
        return Some((Region::of(Place::new(0, 0, screen().0, screen().1)), dc.map));
    }
    Some((gdi.free(&dc).moved(-dc.origin.0, -dc.origin.1), dc.map))
}
pub extern "win64" fn clip_box(hdc: Word, to: *mut Place) -> u32 {
    let Some((free, map)) = free_part(hdc) else { return 0 };
    let b = free.bounds();
    let ((left, top), (right, bottom)) = (map.back((b.left, b.top)), map.back((b.right, b.bottom)));
    put(to, Place { left, top, right, bottom });
    shape_of(&free)
}
pub extern "win64" fn get_clip(hdc: Word, region: Word) -> i32 {
    match change(hdc, None, |dc| Some(dc.clip.clone())) {
        None => -1,
        Some(None) => 0,
        Some(Some(clip)) => if set_region(region, clip) { 1 } else { -1 },
    }
}
pub extern "win64" fn point_visible(hdc: Word, x: i32, y: i32) -> u32 {
    free_part(hdc).is_some_and(|(free, map)| {
        let (x, y) = map.point((x, y));
        free.holds(x, y)
    }).into()
}
pub extern "win64" fn rect_visible(hdc: Word, place: *const Place) -> u32 {
    let p = get(place);
    free_part(hdc).is_some_and(|(free, map)| {
        let ((left, top), (right, bottom)) = (map.point((p.left, p.top)), map.point((p.right, p.bottom)));
        !free.within(&Place::new(left, top, right, bottom).ordered()).is_empty()
    }).into()
}

// Shapes.

static HATCHES: [[u8; 8]; 6] = [
    [0, 0, 0, 0xff, 0, 0, 0, 0],
    [0x08; 8],
    [0x80, 0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x01],
    [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80],
    [0x08, 0x08, 0x08, 0xff, 0x08, 0x08, 0x08, 0x08],
    [0x81, 0x42, 0x24, 0x18, 0x18, 0x24, 0x42, 0x81],
];
fn brush_of(fill: &Fill, dc: &Dc) -> Brush {
    let (x, y) = (dc.origin.0 + dc.brush_at.0, dc.origin.1 + dc.brush_at.1);
    match fill {
        Fill::None => Brush::None,
        Fill::Solid(colour) => Brush::Solid(*colour),
        Fill::Hatch(style, colour) => {
            let rows = &HATCHES[*style as usize % 6];
            let pixels = (0..64).map(|n| if rows[n / 8] & 0x80 >> (n % 8) != 0 { *colour } else { dc.back }).collect();
            Brush::Tiles { picture: Picture { width: 8, height: 8, pixels }, x, y }
        }
        Fill::Pattern(picture, mono) => {
            let mut picture = picture.clone();
            if *mono {
                picture.pixels.iter_mut().for_each(|p| *p = if *p == 0 { dc.text } else { dc.back });
            }
            Brush::Tiles { picture, x, y }
        }
    }
}
/// Fill rows with a brush; between the lines of a hatch nothing is drawn if
/// the background is not.
fn fill_rows(p: &mut Painter<'_>, dc: &Dc, fill: &Fill, rows: impl FnOnce(&mut dyn FnMut(i32, i32, i32))) {
    match fill {
        Fill::Hatch(style, colour) if !dc.opaque => {
            let pattern = &HATCHES[*style as usize % 6];
            let ink = Brush::Solid(*colour);
            let (x0, y0) = (dc.origin.0 + dc.brush_at.0, dc.origin.1 + dc.brush_at.1);
            let bounds = p.clip.bounds();
            rows(&mut |y, from, to| {
                let row = pattern[(y - y0).rem_euclid(8) as usize];
                for x in from.max(bounds.left)..to.min(bounds.right) {
                    if row & 0x80 >> (x - x0).rem_euclid(8) != 0 {
                        p.row(y, x, x + 1, &ink);
                    }
                }
            });
        }
        _ => {
            let brush = brush_of(fill, dc);
            p.shape(&brush, rows);
        }
    }
}
fn place_rows(place: Place) -> impl Fn(&mut dyn FnMut(i32, i32, i32)) {
    move |rows| (place.top..place.bottom).for_each(|y| rows(y, place.left, place.right))
}
fn around(points: &[Point], by: i32) -> Place {
    let Some(&(x, y)) = points.first() else { return Place::default() };
    points.iter().fold(Place::sized(x, y, 1, 1), |all, &(x, y)| all.around(&Place::sized(x, y, 1, 1))).grown(by, by)
}
/// Pixels drawn and left out of each kind of line.
fn dashes(style: u32) -> &'static [i32] {
    match style {
        1 => &[18, 6],
        2 => &[3, 3],
        3 => &[9, 6, 3, 6],
        4 => &[9, 3, 3, 3, 3, 3],
        _ => &[],
    }
}
/// Lines from point to point, in the picture's pixels.
fn stroke(p: &mut Painter<'_>, dc: &Dc, pen: Pen, points: &[Point], closed: bool) -> Place {
    let width = dc.map.size((pen.width, 0)).0.abs().max(1);
    if pen.style == 5 || points.is_empty() {
        return Place::default();
    }
    let ink = Brush::Solid(pen.colour);
    let ends = closed.then(|| points[0]);
    let mut pairs = points.windows(2).map(|w| (w[0], w[1])).chain(ends.map(|first| (points[points.len() - 1], first)));
    if width > 1 {
        if draw::needs_there(p.code) {
            // Every pixel once, however the pieces lie.
            let all = pairs.fold(Region::none(), |all, (a, b)| all.with(&Region::from_rows(|rows| draw::wide_line(a, b, width, rows))));
            all.places.iter().for_each(|place| p.fill(*place, &ink));
        } else {
            pairs.for_each(|(a, b)| p.shape(&ink, |rows| draw::wide_line(a, b, width, rows)));
        }
        return dc.drawn(around(points, width));
    }
    let pattern = dashes(pen.style);
    let whole = pattern.iter().sum::<i32>().max(1);
    let gap = Brush::Solid(dc.back);
    let mut n = 0;
    pairs.by_ref().for_each(|(a, b)| {
        if pattern.is_empty() && a.1 == b.1 {
            // Along a row: at once.
            let (from, to) = if a.0 <= b.0 { (a.0, b.0) } else { (b.0 + 1, a.0 + 1) };
            return p.row(a.1, from, to, &ink);
        }
        draw::thin_line(a, b, |x, y| {
            let mut at = n % whole;
            let part = pattern.iter().position(|&long| {
                at -= long;
                at < 0
            });
            n += 1;
            if part.is_none_or(|part| part % 2 == 0) {
                p.row(y, x, x + 1, &ink);
            } else if dc.opaque {
                p.row(y, x, x + 1, &gap);
            }
        });
    });
    dc.drawn(around(points, 1))
}
fn tools(hdc: Word) -> Option<(Pen, Fill)> {
    let mut gdi = GDI.get();
    let dc = gdi.dc(hdc)?.clone();
    Some((gdi.pen(&dc), gdi.brush(dc.brush, &dc)))
}
fn program_points(points: *const Point, count: usize) -> Vec<Point> {
    (0..count).map(|n| get(points.wrapping_add(n))).collect()
}

/// Whether the DC collects a path, which has these lines then.
fn collected(hdc: Word, figures: impl FnOnce() -> Vec<Vec<Point>>, closed: bool) -> bool {
    if !change(hdc, false, |dc| dc.path.open) {
        return false;
    }
    let figures = figures();
    change(hdc, (), |dc| {
        for figure in figures {
            let figure: Vec<Point> = figure.into_iter().map(|at| dc.map.point(at)).collect();
            let apart = mem::replace(&mut dc.path.apart, closed);
            match dc.path.figures.last_mut() {
                Some((last, false)) if !apart && !closed && last.last() == figure.first() => last.extend(figure.into_iter().skip(1)),
                _ => dc.path.figures.push((figure, closed)),
            }
        }
    });
    true
}
pub extern "win64" fn begin_path(hdc: Word) -> u32 {
    change(hdc, 0, |dc| {
        dc.path = Path { open: true, apart: true, ..Path::default() };
        1
    })
}
pub extern "win64" fn end_path(hdc: Word) -> u32 {
    let ended = change(hdc, false, |dc| {
        let was = mem::replace(&mut dc.path.open, false);
        dc.path.ready |= was;
        was
    });
    // ERROR_CAN_NOT_COMPLETE
    crate::io::answer(if ended { Ok(()) } else { Err(1003) })
}
pub extern "win64" fn abort_path(hdc: Word) -> u32 {
    change(hdc, 0, |dc| {
        dc.path = Path::default();
        1
    })
}
pub extern "win64" fn close_figure(hdc: Word) -> u32 {
    change(hdc, 0, |dc| {
        if !dc.path.open {
            return 0;
        }
        if let Some(last) = dc.path.figures.last_mut() {
            last.1 = true;
        }
        dc.path.apart = true;
        1
    })
}
/// A path is used once.
fn used_path(hdc: Word) -> Option<Vec<(Vec<Point>, bool)>> {
    let path = change(hdc, None, |dc| dc.path.ready.then(|| mem::take(&mut dc.path).figures));
    if path.is_none() {
        crate::thread::set_error(1003);
    }
    path
}
/// The path is lines already.
pub extern "win64" fn flatten_path(hdc: Word) -> u32 {
    change(hdc, false, |dc| dc.path.ready).into()
}
fn draw_path(hdc: Word, fills: bool, strokes: bool) -> u32 {
    let (Some(figures), Some((pen, fill))) = (used_path(hdc), tools(hdc)) else { return 0 };
    paint(hdc, |p, dc| {
        let moved = |line: &Vec<Point>| -> Vec<Point> { line.iter().map(|at| (at.0 + dc.origin.0, at.1 + dc.origin.1)).collect() };
        let all: Vec<Vec<Point>> = figures.iter().map(|(line, _)| moved(line)).collect();
        if fills {
            fill_rows(p, dc, &fill, |rows| draw::polygons(&all, dc.winding, rows));
        }
        all.iter().zip(&figures).fold(Place::default(), |area, (line, (_, closed))| {
            if strokes {
                stroke(p, dc, pen, line, *closed);
            }
            area.around(&dc.drawn(around(line, pen.width + 1)))
        })
    }).into()
}
pub extern "win64" fn stroke_path(hdc: Word) -> u32 {
    draw_path(hdc, false, true)
}
pub extern "win64" fn fill_path(hdc: Word) -> u32 {
    draw_path(hdc, true, false)
}
pub extern "win64" fn stroke_and_fill_path(hdc: Word) -> u32 {
    draw_path(hdc, true, true)
}
fn path_region(hdc: Word) -> Option<Region> {
    let lines: Vec<Vec<Point>> = used_path(hdc)?.into_iter().map(|(line, _)| line).collect();
    let winding = change(hdc, false, |dc| dc.winding);
    Some(Region::from_rows(|rows| draw::polygons(&lines, winding, rows)))
}
pub extern "win64" fn path_to_region(hdc: Word) -> Word {
    path_region(hdc).map_or(0, new_region)
}
pub extern "win64" fn select_clip_path(hdc: Word, how: u32) -> u32 {
    let Some(region) = path_region(hdc) else { return 0 };
    let region = new_region(region);
    let done = ext_select_clip(hdc, region, how);
    delete_object(region);
    (done != 0).into()
}
/// `GetPath`: its points and what each is. PT_CLOSEFIGURE 1, LINETO 2, MOVETO 6
pub extern "win64" fn get_path(hdc: Word, points: *mut Point, kinds: *mut u8, room: i32) -> i32 {
    let Some((figures, map)) = change(hdc, None, |dc| dc.path.ready.then(|| (dc.path.figures.clone(), dc.map))) else {
        crate::thread::set_error(1003);
        return -1;
    };
    let count = figures.iter().map(|(line, _)| line.len()).sum::<usize>() as i32;
    if room == 0 {
        return count;
    }
    if room < count {
        return -1;
    }
    let mut n = 0;
    for (line, closed) in figures {
        for (at, &point) in line.iter().enumerate() {
            put(points.wrapping_add(n), map.back(point));
            put(kinds.wrapping_add(n), if at == 0 { 6 } else { 2 } | u8::from(closed && at + 1 == line.len()));
            n += 1;
        }
    }
    count
}
/// `PolyDraw`: lines and curves, by what each point is.
pub extern "win64" fn poly_draw(hdc: Word, points: *const Point, kinds: *const u8, count: i32) -> u32 {
    let count = count.max(0) as usize;
    let (points, kinds) = (program_points(points, count), crate::raw::bytes(kinds, count));
    let mut first = change(hdc, (0, 0), |dc| dc.at);
    let mut n = 0;
    while n < count {
        let many = match kinds[n] & 6 {
            6 => {
                move_to(hdc, points[n].0, points[n].1, core::ptr::null_mut());
                first = points[n];
                1
            }
            2 => {
                line_to(hdc, points[n].0, points[n].1);
                1
            }
            4 if n + 3 <= count => {
                poly_bezier_to(hdc, points[n..].as_ptr(), 3);
                3
            }
            _ => return 0,
        };
        n += many;
        if kinds[n - 1] & 1 != 0 && close_figure(hdc) == 0 {
            line_to(hdc, first.0, first.1);
        }
    }
    1
}
fn scaled(hdc: Word, by: [i32; 4], old: *mut Point, which: fn(&mut Map) -> &mut Point) -> u32 {
    let now = change(hdc, (0, 0), |dc| *which(&mut dc.map));
    if by.contains(&0) {
        return 0;
    }
    set_size(hdc, now.0 * by[0] / by[1], now.1 * by[2] / by[3], old, which)
}
pub extern "win64" fn scale_view_size(hdc: Word, x: i32, by_x: i32, y: i32, by_y: i32, old: *mut Point) -> u32 {
    scaled(hdc, [x, by_x, y, by_y], old, |map| &mut map.view_size)
}
pub extern "win64" fn scale_window_size(hdc: Word, x: i32, by_x: i32, y: i32, by_y: i32, old: *mut Point) -> u32 {
    scaled(hdc, [x, by_x, y, by_y], old, |map| &mut map.window_size)
}

fn lines(hdc: Word, points: &[Point], closed: bool) -> u32 {
    if collected(hdc, || vec![points.to_vec()], closed) {
        return 1;
    }
    let Some((pen, _)) = tools(hdc) else { return 0 };
    paint(hdc, |p, dc| {
        let points: Vec<Point> = points.iter().map(|&at| dc.pixel(at)).collect();
        stroke(p, dc, pen, &points, closed)
    }).into()
}
pub extern "win64" fn line_to(hdc: Word, x: i32, y: i32) -> u32 {
    let from = change(hdc, (0, 0), |dc| mem::replace(&mut dc.at, (x, y)));
    lines(hdc, &[from, (x, y)], false)
}
pub extern "win64" fn polyline(hdc: Word, points: *const Point, count: i32) -> u32 {
    lines(hdc, &program_points(points, count.max(0) as usize), false)
}
pub extern "win64" fn polyline_to(hdc: Word, points: *const Point, count: u32) -> u32 {
    let mut all = vec![change(hdc, (0, 0), |dc| dc.at)];
    all.extend(program_points(points, count as usize));
    let last = all[all.len() - 1];
    change(hdc, (), |dc| dc.at = last);
    lines(hdc, &all, false)
}
pub extern "win64" fn poly_polyline(hdc: Word, points: *const Point, counts: *const u32, count: u32) -> u32 {
    let mut at = 0;
    (0..count as usize).all(|n| {
        let many = get(counts.wrapping_add(n)) as usize;
        at += many;
        lines(hdc, &program_points(points.wrapping_add(at - many), many), false) != 0
    }).into()
}
fn curves(first: Point, rest: &[Point]) -> Vec<Point> {
    let mut all = vec![first];
    for three in rest.chunks_exact(3) {
        let from = all[all.len() - 1];
        draw::curve(from, three[0], three[1], three[2], |p| all.push(p));
    }
    all
}
pub extern "win64" fn poly_bezier(hdc: Word, points: *const Point, count: u32) -> u32 {
    let all = program_points(points, count as usize);
    if all.len() < 4 || all.len() % 3 != 1 {
        return 0;
    }
    lines(hdc, &curves(all[0], &all[1..]), false)
}
pub extern "win64" fn poly_bezier_to(hdc: Word, points: *const Point, count: u32) -> u32 {
    let all = program_points(points, count as usize);
    let Some(&last) = all.last().filter(|_| all.len().is_multiple_of(3)) else { return 0 };
    let first = change(hdc, (0, 0), |dc| mem::replace(&mut dc.at, last));
    lines(hdc, &curves(first, &all), false)
}
fn polygons(hdc: Word, all: &[Vec<Point>]) -> u32 {
    if collected(hdc, || all.to_vec(), true) {
        return 1;
    }
    let Some((pen, fill)) = tools(hdc) else { return 0 };
    paint(hdc, |p, dc| {
        let all: Vec<Vec<Point>> = all.iter().map(|line| line.iter().map(|&at| dc.pixel(at)).collect()).collect();
        fill_rows(p, dc, &fill, |rows| draw::polygons(&all, dc.winding, rows));
        all.iter().fold(Place::default(), |area, line| {
            stroke(p, dc, pen, line, true);
            area.around(&dc.drawn(around(line, pen.width + 1)))
        })
    }).into()
}
pub extern "win64" fn polygon(hdc: Word, points: *const Point, count: i32) -> u32 {
    if count < 2 { 0 } else { polygons(hdc, &[program_points(points, count as usize)]) }
}
pub extern "win64" fn poly_polygon(hdc: Word, points: *const Point, counts: *const i32, count: i32) -> u32 {
    let mut at = 0;
    let all: Vec<Vec<Point>> = (0..count.max(0) as usize).map(|n| {
        let many = get(counts.wrapping_add(n)).max(0) as usize;
        at += many;
        program_points(points.wrapping_add(at - many), many)
    }).collect();
    polygons(hdc, &all)
}

/// A closed shape: its outline with the pen, what is in that with the brush.
fn outlined(hdc: Word, place: [i32; 4], shape: impl Fn(Place, &mut dyn FnMut(i32, i32, i32))) -> u32 {
    let Some((pen, fill)) = tools(hdc) else { return 0 };
    paint(hdc, |p, dc| {
        let place = dc.place(place[0], place[1], place[2], place[3]).ordered();
        if pen.style == 5 {
            // Without a pen the last row and column stay free.
            let place = Place { right: place.right - 1, bottom: place.bottom - 1, ..place };
            fill_rows(p, dc, &fill, |rows| shape(place, rows));
            return dc.drawn(place);
        }
        let width = dc.map.size((pen.width, 0)).0.abs().max(1);
        // Over the edge by half, except for PS_INSIDEFRAME.
        let over = if pen.style == 6 { 0 } else { width / 2 };
        let outer = Place { left: place.left - over, top: place.top - over, right: place.right + over, bottom: place.bottom + over };
        let inner = outer.grown(-width, -width);
        let mut inside: BTreeMap<i32, (i32, i32)> = BTreeMap::new();
        if !inner.is_empty() {
            shape(inner, &mut |y, from, to| {
                inside.insert(y, (from, to));
            });
        }
        fill_rows(p, dc, &fill, |rows| inside.iter().for_each(|(&y, &(from, to))| rows(y, from, to)));
        let ink = Brush::Solid(pen.colour);
        let dashed = !dashes(pen.style).is_empty() && width == 1;
        p.shape(&ink, |rows| shape(outer, &mut |y, from, to| {
            let mut out = |from: i32, to: i32| {
                if dashed {
                    // Dots along the outline.
                    (from..to).filter(|x| (x + y) / 3 % 2 == 0).for_each(|x| rows(y, x, x + 1));
                } else {
                    rows(y, from, to);
                }
            };
            match inside.get(&y) {
                Some(&(a, b)) => {
                    out(from, a);
                    out(b, to);
                }
                None => out(from, to),
            }
        }));
        dc.drawn(outer)
    }).into()
}
pub extern "win64" fn rectangle(hdc: Word, left: i32, top: i32, right: i32, bottom: i32) -> u32 {
    if collected(hdc, || vec![vec![(left, top), (left, bottom - 1), (right - 1, bottom - 1), (right - 1, top)]], true) {
        return 1;
    }
    outlined(hdc, [left, top, right, bottom], |place, rows| place_rows(place)(rows))
}
pub extern "win64" fn ellipse(hdc: Word, left: i32, top: i32, right: i32, bottom: i32) -> u32 {
    if collected(hdc, || vec![arc_points(left, top, right, bottom, (right, top), (right, top)).0], true) {
        return 1;
    }
    outlined(hdc, [left, top, right, bottom], |place, rows| draw::ellipse(place, rows))
}
pub extern "win64" fn round_rect(hdc: Word, left: i32, top: i32, right: i32, bottom: i32, width: i32, height: i32) -> u32 {
    if collected(hdc, || vec![round_points(Place::new(left, top, right, bottom).ordered(), width.abs(), height.abs())], true) {
        return 1;
    }
    let (width, height) = change(hdc, (0, 0), |dc| dc.map.size((width, height)));
    outlined(hdc, [left, top, right, bottom], |place, rows| draw::round_place(place, width.abs(), height.abs(), rows))
}
/// The outline of a place with round corners.
fn round_points(p: Place, width: i32, height: i32) -> Vec<Point> {
    let (w, h) = (width.min(p.width()), height.min(p.height()));
    let corner = |left: i32, top: i32, from: Point, to: Point| {
        let middle = (left + w / 2, top + h / 2);
        arc_points(left, top, left + w, top + h, (middle.0 + from.0, middle.1 + from.1), (middle.0 + to.0, middle.1 + to.1)).0
    };
    const FAR: i32 = 1000;
    let (right, bottom) = (p.right - w, p.bottom - h);
    [
        corner(right, p.top, (FAR, 0), (0, -FAR)),
        corner(p.left, p.top, (0, -FAR), (-FAR, 0)),
        corner(p.left, bottom, (-FAR, 0), (0, FAR)),
        corner(right, bottom, (0, FAR), (FAR, 0)),
    ].concat()
}
/// Points of a part of an ellipse, against the clock from one direction to
/// another.
#[allow(clippy::too_many_arguments)]
fn arc_points(left: i32, top: i32, right: i32, bottom: i32, from: Point, to: Point) -> (Vec<Point>, Point) {
    let place = Place::new(left, top, right, bottom).ordered();
    let (a, b) = (f64::from(place.width() - 1) / 2.0, f64::from(place.height() - 1) / 2.0);
    let middle = (f64::from(place.left) + a, f64::from(place.top) + b);
    let angle = |p: Point| libm::atan2((middle.1 - f64::from(p.1)) / b.max(0.5), (f64::from(p.0) - middle.0) / a.max(0.5));
    let (first, mut last) = (angle(from), angle(to));
    const ROUND: f64 = core::f64::consts::TAU;
    if last <= first {
        last += ROUND;
    }
    let steps = ((a + b) as i32 / 2).clamp(8, 400);
    let steps = libm::ceil((last - first) / ROUND * f64::from(steps)).max(1.0) as i32;
    let whole = |v: f64| libm::floor(v + 0.5) as i32;
    let points = (0..=steps).map(|n| {
        let at = first + (last - first) * f64::from(n) / f64::from(steps);
        (whole(middle.0 + a * libm::cos(at)), whole(middle.1 - b * libm::sin(at)))
    });
    (points.collect(), (whole(middle.0), whole(middle.1)))
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn arc(hdc: Word, l: i32, t: i32, r: i32, b: i32, x1: i32, y1: i32, x2: i32, y2: i32) -> u32 {
    lines(hdc, &arc_points(l, t, r, b, (x1, y1), (x2, y2)).0, false)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn arc_to(hdc: Word, l: i32, t: i32, r: i32, b: i32, x1: i32, y1: i32, x2: i32, y2: i32) -> u32 {
    let mut points = vec![change(hdc, (0, 0), |dc| dc.at)];
    points.extend(arc_points(l, t, r, b, (x1, y1), (x2, y2)).0);
    let last = points[points.len() - 1];
    change(hdc, (), |dc| dc.at = last);
    lines(hdc, &points, false)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn chord(hdc: Word, l: i32, t: i32, r: i32, b: i32, x1: i32, y1: i32, x2: i32, y2: i32) -> u32 {
    polygons(hdc, &[arc_points(l, t, r, b, (x1, y1), (x2, y2)).0])
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn pie(hdc: Word, l: i32, t: i32, r: i32, b: i32, x1: i32, y1: i32, x2: i32, y2: i32) -> u32 {
    let (mut points, middle) = arc_points(l, t, r, b, (x1, y1), (x2, y2));
    points.push(middle);
    polygons(hdc, &[points])
}

/// Fill a place, in the program's units, with a brush whatever is selected.
pub fn fill(hdc: Word, place: Place, brush: Word) -> bool {
    let Some(fill) = change(hdc, None, |dc| Some(dc.clone())).map(|dc| GDI.get().brush(brush, &dc)) else { return false };
    paint_as(hdc, Some(COPY_PATTERN), |p, dc| {
        let place = dc.place(place.left, place.top, place.right, place.bottom).ordered().common(&p.clip.bounds());
        fill_rows(p, dc, &fill, place_rows(place));
        dc.drawn(place)
    })
}
pub fn fill_colour(hdc: Word, place: Place, colour: u32) -> bool {
    paint_as(hdc, Some(COPY_PATTERN), |p, dc| {
        let place = dc.place(place.left, place.top, place.right, place.bottom).ordered();
        p.fill(place, &Brush::Solid(colour));
        dc.drawn(place)
    })
}
/// Every second pixel around a place turned over: where the keyboard is.
pub fn dotted_frame(hdc: Word, place: Place) -> bool {
    paint_as(hdc, Some(draw::mode(7)), |p, dc| {
        let place = dc.place(place.left, place.top, place.right, place.bottom);
        let ink = Brush::Solid(0xff_ffff);
        for y in place.top..place.bottom {
            let edge = y == place.top || y == place.bottom - 1;
            let step = if edge { 1 } else { (place.width() - 1).max(1) as usize };
            for x in (place.left..place.right).step_by(step).filter(|x| (x + y) % 2 == 0) {
                p.row(y, x, x + 1, &ink);
            }
        }
        dc.drawn(place)
    })
}
fn region_painted(hdc: Word, region: &Region, brush: Option<Word>, code: Option<u8>) -> u32 {
    let Some(copy) = change(hdc, None, |dc| Some(dc.clone())) else { return 0 };
    let fill = GDI.get().brush(brush.unwrap_or(copy.brush), &copy);
    paint_as(hdc, code, |p, dc| {
        for place in &region.places {
            let ((left, top), (right, bottom)) = (dc.pixel((place.left, place.top)), dc.pixel((place.right, place.bottom)));
            fill_rows(p, dc, &fill, place_rows(Place { left, top, right, bottom }.ordered().common(&p.clip.bounds())));
        }
        Place::ALL
    }).into()
}
pub extern "win64" fn fill_region(hdc: Word, region: Word, brush: Word) -> u32 {
    region_copy(region).map_or(0, |r| region_painted(hdc, &r, Some(brush), Some(COPY_PATTERN)))
}
pub extern "win64" fn paint_region(hdc: Word, region: Word) -> u32 {
    region_copy(region).map_or(0, |r| region_painted(hdc, &r, None, None))
}
pub extern "win64" fn invert_region(hdc: Word, region: Word) -> u32 {
    region_copy(region).map_or(0, |r| region_painted(hdc, &r, None, Some(draw::mode(6))))
}
pub extern "win64" fn frame_region(hdc: Word, region: Word, brush: Word, width: i32, height: i32) -> u32 {
    let Some(region) = region_copy(region) else { return 0 };
    // What stays inside when it is moved every way.
    let inner = [(width, 0), (-width, 0), (0, height), (0, -height)].iter().fold(region.clone(), |inner, by| inner.common(&region.moved(by.0, by.1)));
    region_painted(hdc, &region.less(&inner), Some(brush), Some(COPY_PATTERN))
}
pub extern "win64" fn get_pixel(hdc: Word, x: i32, y: i32) -> u32 {
    let mut found = NO_COLOUR;
    paint(hdc, |p, dc| {
        let (x, y) = dc.pixel((x, y));
        if p.clip.holds(x, y) {
            found = colour(p.on.get(x, y));
        }
        Place::default()
    });
    found
}
pub extern "win64" fn set_pixel(hdc: Word, x: i32, y: i32, to: u32) -> u32 {
    let mut done = NO_COLOUR;
    paint_as(hdc, Some(COPY_PATTERN), |p, dc| {
        let (x, y) = dc.pixel((x, y));
        if p.clip.holds(x, y) {
            p.row(y, x, x + 1, &Brush::Solid(colour(to)));
            done = to & 0xff_ffff;
        }
        dc.drawn(Place::sized(x, y, 1, 1))
    });
    done
}
pub extern "win64" fn set_pixel_v(hdc: Word, x: i32, y: i32, to: u32) -> u32 {
    (set_pixel(hdc, x, y, to) != NO_COLOUR).into()
}
/// Kind 0: up to the edge of this colour; 1: as far as this colour goes.
pub extern "win64" fn ext_flood_fill(hdc: Word, x: i32, y: i32, limit: u32, kind: u32) -> u32 {
    let Some((_, fill)) = tools(hdc) else { return 0 };
    let limit = colour(limit) & 0xff_ffff;
    let mut any = false;
    paint(hdc, |p, dc| {
        let start = dc.pixel((x, y));
        let bounds = p.clip.bounds();
        let inside = |p: &Painter<'_>, x: i32, y: i32| p.clip.holds(x, y) && (p.on.get(x, y) & 0xff_ffff == limit) == (kind == 1);
        let mut done = vec![false; (bounds.width() * bounds.height()).max(0) as usize];
        let at = |x: i32, y: i32| ((y - bounds.top) * bounds.width() + x - bounds.left) as usize;
        let mut rows = Vec::new();
        let mut open = vec![start];
        while let Some((x, y)) = open.pop() {
            if !bounds.holds(x, y) || done[at(x, y)] || !inside(p, x, y) {
                continue;
            }
            let from = (bounds.left..x).rev().take_while(|&x| !done[at(x, y)] && inside(p, x, y)).last().unwrap_or(x);
            let to = (x + 1..bounds.right).take_while(|&x| !done[at(x, y)] && inside(p, x, y)).last().unwrap_or(x) + 1;
            for x in from..to {
                done[at(x, y)] = true;
                open.extend([(x, y - 1), (x, y + 1)]);
            }
            rows.push((y, from, to));
        }
        any = !rows.is_empty();
        fill_rows(p, dc, &fill, |out| rows.iter().for_each(|&(y, from, to)| out(y, from, to)));
        dc.drawn(bounds)
    });
    any.into()
}
pub extern "win64" fn flood_fill(hdc: Word, x: i32, y: i32, limit: u32) -> u32 {
    ext_flood_fill(hdc, x, y, limit, 0)
}

// Pictures.

pub extern "win64" fn compatible_bitmap(hdc: Word, width: i32, height: i32) -> Word {
    let mono = {
        let mut gdi = GDI.get();
        let Some(dc) = gdi.dc(hdc) else { return 0 };
        let (target, bitmap) = (dc.target, dc.bitmap);
        target == Target::Memory && match gdi.objects.get(&bitmap) {
            Some(Object::Bitmap(bitmap)) => bitmap.mono,
            _ => bitmap == STOCK_BITMAP,
        }
    };
    if width <= 0 || height <= 0 { 0 } else { Picture::new(width, height).map_or(0, |p| new_bitmap(p, mono)) }
}
pub extern "win64" fn create_bitmap(width: i32, height: i32, planes: u32, bits: u32, from: *const u8) -> Word {
    let bits = planes * bits;
    if width <= 0 || height <= 0 || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32) {
        return 0;
    }
    let Some(mut picture) = Picture::new(width, height) else { return 0 };
    if !from.is_null() {
        fill_from(&mut picture, bits, from);
    }
    new_bitmap(picture, bits == 1)
}
/// The layout of a bitmap's own bits: rows of whole pairs of bytes from the top.
fn own_layout(width: i32, height: i32, bits: u32) -> Layout {
    let colours = match bits {
        1 => vec![0, 0xff_ffff],
        4 | 8 => {
            let mut all: Vec<u32> = PALETTE.iter().map(|&c| colour(c)).collect();
            all.resize(1 << bits, 0);
            all
        }
        _ => Vec::new(),
    };
    Layout {
        width,
        height,
        bits,
        stride: (width as usize * bits as usize).div_ceil(16) * 2,
        masks: if bits == 16 { [0xf800, 0x7e0, 0x1f] } else { [0xff_0000, 0xff00, 0xff] },
        colours,
        ..Layout::default()
    }
}
fn fill_from(picture: &mut Picture, bits: u32, from: *const u8) {
    let layout = own_layout(picture.width, picture.height, bits);
    if let Some(read) = layout.picture(bytes(from, layout.bytes())) {
        *picture = read;
    }
}
pub extern "win64" fn bitmap_indirect(from: *const u32) -> Word {
    let form = get(from.wrapping_add(4));
    create_bitmap(get(from.wrapping_add(1)) as i32, get(from.wrapping_add(2)) as i32, form & 0xffff, form >> 16, get(from.wrapping_add(either(6, 5)).cast()))
}
pub extern "win64" fn get_bitmap_bits(bitmap: Word, count: i32, to: *mut u8) -> i32 {
    let Some((picture, mono)) = bitmap_copy(bitmap) else { return 0 };
    let layout = own_layout(picture.width, picture.height, if mono { 1 } else { 32 });
    let mut all = vec![0; layout.bytes()];
    write_rows(&picture, &layout, &mut all, 0);
    if to.is_null() {
        return all.len() as i32;
    }
    let count = all.len().min(count.max(0) as usize);
    room(to, count).copy_from_slice(&all[..count]);
    count as i32
}
pub extern "win64" fn set_bitmap_bits(bitmap: Word, count: u32, from: *const u8) -> i32 {
    let mut gdi = GDI.get();
    let Some(Object::Bitmap(Bitmap { mono, bits: Bits::Ours(picture) })) = gdi.objects.get_mut(&bitmap) else { return 0 };
    let layout = own_layout(picture.width, picture.height, if *mono { 1 } else { 32 });
    let count = layout.bytes().min(count as usize);
    let given = bytes(from, count);
    for (y, row) in given.chunks_exact(layout.stride).enumerate() {
        (0..layout.width).for_each(|x| picture.set(x, y as i32, layout.get(row, x)));
    }
    count as i32
}
fn write_rows(picture: &Picture, layout: &Layout, to: &mut [u8], first: i32) {
    for y in 0..layout.height {
        let at = layout.row(y);
        // A picture is from the top, `first` rows of the other lie before it.
        let from = if layout.bottom_up { picture.height - layout.height - first + y } else { first + y };
        if let Some(row) = to.get_mut(at..at + layout.stride) {
            for x in 0..layout.width.min(picture.width) {
                if (0..picture.height).contains(&from) {
                    layout.set(row, x, picture.get(x, from));
                }
            }
        }
    }
}
/// The head of a DIB in the program's memory; `usage` 1: its colours are
/// numbers of the palette's.
fn dib_layout(info: *const u8, usage: u32) -> Option<Layout> {
    let head = if get(info.cast::<u32>()) == 12 { 12 } else { 40 };
    let size = dib::header_bytes(bytes(info, head))?;
    let palette: Vec<u32> = PALETTE.iter().map(|&c| colour(c)).collect();
    Layout::read(bytes(info, size), (usage == 1).then_some(&palette))
}
/// One whose pixels follow its head.
fn packed_dib(from: *const u8, usage: u32) -> Option<(Layout, *const u8)> {
    let from = if from.is_null() { return None } else { from };
    let layout = dib_layout(from, usage)?;
    let bits = from.wrapping_add(layout.pixels);
    Some((layout, bits))
}
/// How many bytes a packed bitmap has is said in its head.
fn dib_picture(info: *const u8, bits: *const u8, usage: u32) -> Option<Picture> {
    let layout = dib_layout(info, usage)?;
    let count = if layout.packed { get(info.wrapping_add(20).cast::<u32>()) as usize } else { layout.bytes() };
    layout.picture(bytes(bits, count))
}
pub extern "win64" fn create_dib_section(_hdc: Word, info: *const u8, usage: u32, to: *mut Word, mapping: Word, offset: u32) -> Word {
    maybe(to, 0);
    let Some(layout) = dib_layout(info, usage).filter(|l| !l.packed) else { return 0 };
    let at = if mapping != 0 { crate::io::map_view(mapping, 2, 0, 0, 0) + Word::from(offset) } else { memory::take(layout.bytes(), 8) };
    if at == Word::from(offset) && mapping != 0 || at == 0 {
        return 0;
    }
    maybe(to, at);
    GDI.get().add(Object::Bitmap(Bitmap { mono: false, bits: Bits::Program(Section { layout, at: at as *mut u8, ours: mapping == 0 }) }))
}
/// A bitmap whose pixels the program can reach, with these in it.
pub fn section_of(layout: Layout, pixels: &[u8]) -> Option<Word> {
    let count = layout.bytes();
    let from = pixels.get(..count).filter(|_| !layout.packed)?;
    let at = memory::take(count, 8);
    if at == 0 {
        return None;
    }
    room(at as *mut u8, count).copy_from_slice(from);
    Some(GDI.get().add(Object::Bitmap(Bitmap { mono: false, bits: Bits::Program(Section { layout, at: at as *mut u8, ours: true }) })))
}
pub fn section_from(picture: &Picture) -> Option<Word> {
    let layout = own_layout(picture.width, picture.height, 32);
    let mut all = vec![0; layout.bytes()];
    write_rows(picture, &layout, &mut all, 0);
    section_of(layout, &all)
}
/// What a font is like, or the usual one for what is none.
pub fn font_of(font: Word) -> Font {
    GDI.get().font(font)
}
pub extern "win64" fn create_dib_bitmap(_hdc: Word, head: *const u8, flags: u32, bits: *const u8, info: *const u8, usage: u32) -> Word {
    // CBM_INIT
    if flags & 4 != 0 && !bits.is_null() && !info.is_null() {
        return dib_picture(info, bits, usage).map_or(0, |p| new_bitmap(p, false));
    }
    let Some(layout) = dib_layout(head, 0) else { return 0 };
    Picture::new(layout.width, layout.height).map_or(0, |p| new_bitmap(p, false))
}
pub extern "win64" fn get_dib_bits(_hdc: Word, bitmap: Word, first: u32, count: u32, to: *mut u8, info: *mut u32, usage: u32) -> i32 {
    let Some((picture, mono)) = bitmap_copy(bitmap) else { return 0 };
    let core = get(info) == 12;
    let bits = if core { get(info.wrapping_byte_add(10).cast::<u16>()) } else { get(info.wrapping_byte_add(14).cast::<u16>()) };
    if bits == 0 && !core {
        // Only what it is like.
        let depth = if mono { 1 } else { 32 };
        let size = dib::stride(picture.width, depth) as u32 * picture.height as u32;
        let head = [picture.width as u32, picture.height as u32, 1 | depth << 16, 0, size, 0, 0, 0, 0];
        head.into_iter().enumerate().for_each(|(n, v)| put(info.wrapping_add(1 + n), v));
        return picture.height;
    }
    // The colours it is to have, where it has a table.
    if !core && bits <= 8 && usage == 0 {
        let table = info.wrapping_byte_add(get(info) as usize);
        let own = own_layout(1, 1, u32::from(bits)).colours;
        own.iter().enumerate().for_each(|(n, &c)| put(table.wrapping_add(n), c));
    }
    let Some(mut layout) = dib_layout(info.cast(), usage).filter(|l| !l.packed) else { return 0 };
    if !core {
        put(info.wrapping_add(5), layout.bytes() as u32);
    }
    if to.is_null() {
        return layout.height;
    }
    let count = (count as i32).min(picture.height - first as i32).max(0);
    layout.height = count;
    write_rows(&picture, &layout, room(to, layout.bytes()), first as i32);
    count
}
pub extern "win64" fn set_dib_bits(_hdc: Word, bitmap: Word, first: u32, count: u32, from: *const u8, info: *const u8, usage: u32) -> i32 {
    let Some(mut layout) = dib_layout(info, usage) else { return 0 };
    let whole = layout.height;
    if !layout.packed {
        layout.height = (count as i32).min(whole);
    }
    let size = if layout.packed { get(info.wrapping_add(20).cast::<u32>()) as usize } else { layout.bytes() };
    let Some(given) = layout.picture(bytes(from, size)) else { return 0 };
    let mut gdi = GDI.get();
    let Some(Object::Bitmap(to)) = gdi.objects.get_mut(&bitmap) else { return 0 };
    let (width, height) = to.size();
    let top = if layout.bottom_up { whole - first as i32 - given.height } else { first as i32 };
    for y in 0..given.height {
        for x in 0..given.width.min(width) {
            if (0..height).contains(&(top + y)) {
                to.set(x, top + y, given.get(x, y));
            }
        }
    }
    given.height
}
fn colour_table(hdc: Word, f: impl FnOnce(&mut Vec<u32>) -> u32) -> u32 {
    let mut gdi = GDI.get();
    let Some(bitmap) = gdi.dc(hdc).map(|dc| dc.bitmap) else { return 0 };
    match gdi.objects.get_mut(&bitmap) {
        Some(Object::Bitmap(Bitmap { bits: Bits::Program(section), .. })) => f(&mut section.layout.colours),
        _ => 0,
    }
}
pub extern "win64" fn set_dib_colours(hdc: Word, first: u32, count: u32, from: *const u32) -> u32 {
    colour_table(hdc, |table| {
        let places = table.iter_mut().skip(first as usize).take(count as usize);
        places.enumerate().map(|(n, to)| *to = get(from.wrapping_add(n)) & 0xff_ffff).count() as u32
    })
}
pub extern "win64" fn get_dib_colours(hdc: Word, first: u32, count: u32, to: *mut u32) -> u32 {
    colour_table(hdc, |table| table.iter().skip(first as usize).take(count as usize).enumerate().map(|(n, &c)| put(to.wrapping_add(n), c)).count() as u32)
}

/// What a device context shows at a place of its own units, with its colours;
/// also whether it is black and white. What is outside is black.
fn grab(hdc: Word, x: i32, y: i32, width: i32, height: i32) -> Option<(Picture, bool, Place)> {
    let mut gdi = GDI.get();
    let dc = gdi.dc(hdc)?.clone();
    let place = dc.place(x, y, x.wrapping_add(width), y.wrapping_add(height));
    let area = place.ordered();
    // As large as what there is of it.
    let all = area.common(&gdi.target_bounds(&dc));
    let mut picture = Picture::new(all.width().max(0), all.height().max(0))?;
    let mut copy = |from: &dyn Pixels| {
        (all.top..all.bottom).for_each(|y| (all.left..all.right).for_each(|x| picture.set(x - all.left, y - all.top, from.get(x, y))));
    };
    let mut mono = false;
    match dc.target {
        Target::Screen => return None,
        Target::Window(window) => copy(&gdi.surfaces.get(&window)?.picture),
        Target::Memory | Target::Page => match gdi.objects.get(&dc.bitmap) {
            Some(Object::Bitmap(bitmap)) => {
                mono = bitmap.mono;
                copy(bitmap);
            }
            _ => mono = true,
        },
    }
    Some((picture, mono, place.moved(-all.left, -all.top)))
}
fn is_mono(gdi: &mut Gdi, hdc: Word) -> bool {
    let bitmap = gdi.dc(hdc).map_or(0, |dc| dc.bitmap);
    matches!(gdi.objects.get(&bitmap), Some(Object::Bitmap(bitmap)) if bitmap.mono)
}
#[allow(clippy::too_many_arguments)]
fn blit(hdc: Word, to: [i32; 4], source: Word, from: [i32; 4], rop: u32, see: Option<u32>) -> u32 {
    let code = (rop >> 16) as u8;
    let Some((_, fill)) = tools(hdc) else { return 0 };
    if !draw::needs_source(code) {
        return paint_as(hdc, Some(code), |p, dc| {
            let place = dc.place(to[0], to[1], to[0].wrapping_add(to[2]), to[1].wrapping_add(to[3])).ordered().common(&p.clip.bounds());
            fill_rows(p, dc, &fill, place_rows(place));
            dc.drawn(place)
        }).into();
    }
    let Some((mut picture, mono, part)) = grab(source, from[0], from[1], from[2], from[3]) else { return 0 };
    let to_mono = is_mono(&mut GDI.get(), hdc);
    let back = change(source, 0, |dc| dc.back);
    if to_mono && !mono {
        // Its background's colour is white, all others are black.
        picture.pixels.iter_mut().for_each(|p| *p = if *p & 0xff_ffff == back { 0xff_ffff } else { 0 });
    }
    paint_as(hdc, Some(code), |p, dc| {
        if mono && !to_mono {
            picture.pixels.iter_mut().for_each(|p| *p = if *p == 0 { dc.text } else { dc.back });
        }
        let place = dc.place(to[0], to[1], to[0].wrapping_add(to[2]), to[1].wrapping_add(to[3]));
        let brush = brush_of(&fill, dc);
        p.picture(place, &picture, part, &brush, &|colour, _| (see != Some(colour & 0xff_ffff)).then_some(colour));
        dc.drawn(place.ordered())
    }).into()
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn bit_blt(hdc: Word, x: i32, y: i32, width: i32, height: i32, source: Word, sx: i32, sy: i32, rop: u32) -> u32 {
    blit(hdc, [x, y, width, height], source, [sx, sy, width, height], rop, None)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn stretch_blt(hdc: Word, x: i32, y: i32, w: i32, h: i32, source: Word, sx: i32, sy: i32, sw: i32, sh: i32, rop: u32) -> u32 {
    blit(hdc, [x, y, w, h], source, [sx, sy, sw, sh], rop, None)
}
pub extern "win64" fn pat_blt(hdc: Word, x: i32, y: i32, width: i32, height: i32, rop: u32) -> u32 {
    if draw::needs_source((rop >> 16) as u8) { 0 } else { blit(hdc, [x, y, width, height], 0, [0; 4], rop, None) }
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn transparent_blt(hdc: Word, x: i32, y: i32, w: i32, h: i32, source: Word, sx: i32, sy: i32, sw: i32, sh: i32, see: u32) -> u32 {
    blit(hdc, [x, y, w, h], source, [sx, sy, sw, sh], 0xcc_0020, Some(colour(see) & 0xff_ffff))
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn alpha_blend(hdc: Word, x: i32, y: i32, w: i32, h: i32, source: Word, sx: i32, sy: i32, sw: i32, sh: i32, how: u32) -> u32 {
    let Some((picture, _, part)) = grab(source, sx, sy, sw, sh) else { return 0 };
    let (all, own) = (how >> 16 & 0xff, how >> 24 & 1 != 0);
    paint_as(hdc, Some(COPY_SOURCE), |p, dc| {
        let place = dc.place(x, y, x.wrapping_add(w), y.wrapping_add(h));
        p.picture(place, &picture, part, &Brush::None, &|colour, there| {
            let cover = if own { (colour >> 24) * all / 255 } else { all };
            // Its colours are already as strong as its alpha says.
            let part = |shift: u32| {
                let (over, under) = (colour >> shift & 0xff, there >> shift & 0xff);
                ((over * all + under * (255 - cover) + 127) / 255).min(255) << shift
            };
            Some(part(0) | part(8) | part(16) | (cover + (there >> 24) * (255 - cover) / 255) << 24)
        });
        dc.drawn(place)
    }).into()
}
/// Triangles and rectangles whose colours go over into each other.
pub extern "win64" fn gradient_fill(hdc: Word, points: *const u32, count: u32, mesh: *const u32, parts: u32, mode: u32) -> u32 {
    // TRIVERTEX: x, y, and red, green, blue, alpha of 16 bits.
    let corner = |n: u32| {
        let at = points.wrapping_add(n as usize * 4);
        let part = |n: usize| i64::from(get(at.wrapping_add(2).cast::<u16>().wrapping_add(n)) >> 8);
        (get(at) as i32, get(at.wrapping_add(1)) as i32, [part(0), part(1), part(2)])
    };
    let mix = |weights: &[(i64, [i64; 3])]| {
        let sum = weights.iter().map(|w| w.0).sum::<i64>().max(1);
        (0..3).fold(0, |colour, n| colour << 8 | (weights.iter().map(|w| w.0 * w.1[n]).sum::<i64>() / sum) as u32)
    };
    let size = if mode == 2 { 3 } else { 2 };
    let numbers: Vec<u32> = (0..parts as usize * size).map(|n| get(mesh.wrapping_add(n))).collect();
    if mode > 2 || numbers.iter().any(|&n| n >= count) {
        return 0;
    }
    paint_as(hdc, Some(COPY_PATTERN), |p, dc| {
        for part in numbers.chunks_exact(size) {
            let (a, b) = (corner(part[0]), corner(part[1]));
            let (pa, pb) = (dc.pixel((a.0, a.1)), dc.pixel((b.0, b.1)));
            if mode != 2 {
                let (a, b) = if mode == 0 && pa.0 > pb.0 || mode == 1 && pa.1 > pb.1 { (b.2, a.2) } else { (a.2, b.2) };
                let place = Place::new(pa.0, pa.1, pb.0, pb.1).ordered();
                let steps = if mode == 0 { place.width() } else { place.height() };
                for n in 0..steps {
                    let ink = Brush::Solid(mix(&[(i64::from(steps - n), a), (i64::from(n), b)]));
                    let line = if mode == 0 { Place { left: place.left + n, right: place.left + n + 1, ..place } } else { Place { top: place.top + n, bottom: place.top + n + 1, ..place } };
                    p.fill(line, &ink);
                }
                continue;
            }
            let c = corner(part[2]);
            let pc = dc.pixel((c.0, c.1));
            let side = |p: Point, q: Point, r: Point| i64::from(q.0 - p.0) * i64::from(r.1 - p.1) - i64::from(q.1 - p.1) * i64::from(r.0 - p.0);
            let whole = side(pa, pb, pc);
            let mut rows = Vec::new();
            draw::polygons(&[vec![pa, pb, pc]], true, &mut |y, from, to| rows.push((y, from, to)));
            for (y, from, to) in rows {
                for x in from..to {
                    let weights = [(side(pb, pc, (x, y)), a.2), (side(pc, pa, (x, y)), b.2), (side(pa, pb, (x, y)), c.2)];
                    let weights = weights.map(|(w, colour)| ((w * whole.signum()).max(0), colour));
                    p.row(y, x, x + 1, &Brush::Solid(mix(&weights)));
                }
            }
        }
        Place::ALL
    }).into()
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn stretch_dib(
    hdc: Word, x: i32, y: i32, w: i32, h: i32, sx: i32, sy: i32, sw: i32, sh: i32, bits: *const u8, info: *const u8, usage: u32, rop: u32,
) -> i32 {
    let (Some(layout), Some(picture)) = (dib_layout(info, usage), dib_picture(info, bits, usage)) else { return 0 };
    let Some((_, fill)) = tools(hdc) else { return 0 };
    // Counted from the bottom, as its rows are.
    let top = if layout.bottom_up { layout.height - sy - sh } else { sy };
    let done = paint_as(hdc, Some((rop >> 16) as u8), |p, dc| {
        let place = dc.place(x, y, x.wrapping_add(w), y.wrapping_add(h));
        p.picture(place, &picture, Place::sized(sx, top, sw, sh), &brush_of(&fill, dc), &|colour, _| Some(colour));
        dc.drawn(place.ordered())
    });
    if done { layout.height } else { 0 }
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn set_dib_to_device(
    hdc: Word, x: i32, y: i32, w: u32, h: u32, sx: i32, sy: i32, first: u32, count: u32, bits: *const u8, info: *const u8, usage: u32,
) -> i32 {
    let Some(mut layout) = dib_layout(info, usage) else { return 0 };
    let whole = layout.height;
    if !layout.packed {
        layout.height = (count as i32).min(whole);
    }
    let size = if layout.packed { get(info.wrapping_add(20).cast::<u32>()) as usize } else { layout.bytes() };
    let Some(picture) = layout.picture(bytes(bits, size)) else { return 0 };
    // Which of the whole picture's rows is the first of the place, and which
    // the first there is.
    let (top, there) = if layout.bottom_up { (whole - sy - h as i32, whole - first as i32 - layout.height) } else { (sy, first as i32) };
    let done = paint_as(hdc, Some(COPY_SOURCE), |p, dc| {
        let at = dc.pixel((x, y));
        let part = Place::sized(sx, top - there, w as i32, h as i32);
        let seen = part.common(&picture.bounds());
        let to = seen.moved(at.0 - part.left, at.1 - part.top);
        p.picture(to, &picture, seen, &Brush::None, &|colour, _| Some(colour));
        dc.drawn(to)
    });
    if done { layout.height } else { 0 }
}

// Palettes: every colour can be shown, so they only keep what they are told.

pub extern "win64" fn create_palette(from: *const u16) -> Word {
    let count = get(from.wrapping_add(1)) as usize;
    let colours = (0..count).map(|n| get(from.wrapping_add(2).cast::<u32>().wrapping_add(n)) & 0xff_ffff).collect();
    GDI.get().add(Object::Palette(colours))
}
pub extern "win64" fn select_palette(hdc: Word, palette: Word, _back: u32) -> Word {
    if object_type(palette) != 5 { 0 } else { change(hdc, 0, |dc| mem::replace(&mut dc.palette, palette)) }
}
pub extern "win64" fn realize_palette(hdc: Word) -> u32 {
    change(hdc, u32::MAX, |_| 0)
}
pub extern "win64" fn palette_entries(palette: Word, first: u32, count: u32, to: *mut u32) -> u32 {
    let own = stock(palette);
    let gdi = GDI.get();
    let Some(Object::Palette(colours)) = gdi.objects.get(&palette).or(own.as_ref()) else { return 0 };
    if to.is_null() {
        return colours.len() as u32;
    }
    colours.iter().skip(first as usize).take(count as usize).enumerate().map(|(n, &c)| put(to.wrapping_add(n), c)).count() as u32
}

pub extern "win64" fn set_palette_entries(palette: Word, first: u32, count: u32, from: *const u32) -> u32 {
    let mut gdi = GDI.get();
    let Some(Object::Palette(colours)) = gdi.objects.get_mut(&palette) else { return 0 };
    colours.iter_mut().skip(first as usize).take(count as usize).enumerate().map(|(n, to)| *to = get(from.wrapping_add(n)) & 0xff_ffff).count() as u32
}

// Text.

pub fn characters(from: &[u16]) -> impl Iterator<Item = (char, usize)> + '_ {
    char::decode_utf16(from.iter().copied()).map(|c| c.unwrap_or('\u{fffd}')).map(|c| (c, c.len_utf16()))
}
fn dc_look(hdc: Word) -> Option<(Dc, Font, Look)> {
    let mut gdi = GDI.get();
    let dc = Dc { saved: Vec::new(), ..gdi.dc(hdc)?.clone() };
    let font = gdi.font(dc.font);
    let look = dc.look(&font);
    Some((dc, font, look))
}
/// What a text of this font shows. The letters of Marlett are the signs of windows: they
/// are taken from where all fonts have them.
fn shown<'a>(font: &Font, from: &'a [u16]) -> Cow<'a, [u16]> {
    let is_signs = font.face.iter().take_while(|&&unit| unit != 0).copied().map(small_letter).eq("marlett".encode_utf16());
    if !is_signs {
        return Cow::Borrowed(from);
    }
    Cow::Owned(from.iter().map(|&unit| match u8::try_from(unit).unwrap_or(0) {
        b'0' => 0x5f,
        b'1' | b'2' => 0x25a1,
        b'3' => 0x25c0,
        b'4' | b'8' => 0x25b6,
        b'5' | b't' => 0x25b2,
        b'6' | b'u' => 0x25bc,
        b'a' | b'b' => 0x2713,
        b'h' | b'i' | b'n' => 0x25cf,
        b'r' => 0xd7,
        b's' => 0x3f,
        _ => 0x20,
    }).collect())
}
fn small_letter(unit: u16) -> u16 {
    u8::try_from(unit).map_or(unit, |byte| byte.to_ascii_lowercase().into())
}
/// How far each unit of a text goes, in pixels.
fn steps(dc: &Dc, look: Look, from: &[u16]) -> Vec<i32> {
    let mut all = Vec::with_capacity(from.len());
    let extra = dc.map.size((dc.extra, 0)).0;
    for (ch, units) in characters(from) {
        let mut wide = font::advance(look, ch) + extra;
        if ch == ' ' && dc.spread.1 != 0 {
            wide += dc.spread.0 / dc.spread.1;
        }
        all.push(wide);
        all.extend(core::iter::repeat_n(0, units - 1));
    }
    all
}
/// A text's width and height in the program's units.
pub fn extent(hdc: Word, from: &[u16]) -> Point {
    let Some((dc, font, look)) = dc_look(hdc) else { return (0, 0) };
    let from = &*shown(&font, from);
    let (up, down) = font::height(look);
    dc.map.back_size((steps(&dc, look, from).iter().sum(), up + down))
}
/// ExtTextOut: 2 fills the place, 4 stays in it.
fn write(hdc: Word, x: i32, y: i32, options: u32, place: Option<Place>, from: &[u16], distances: Option<Vec<i32>>) -> bool {
    let Some((dc, font, look)) = dc_look(hdc) else { return false };
    let from = &*shown(&font, from);
    let (up, down) = font::height(look);
    let steps = distances.map_or_else(|| steps(&dc, look, from), |d| d.iter().map(|&d| dc.map.size((d, 0)).0).collect());
    let wide = steps.iter().sum::<i32>();
    let (x, y) = if dc.align & 1 != 0 { dc.at } else { (x, y) };
    let done = paint_as(hdc, Some(COPY_PATTERN), |p, dc| {
        let at = dc.pixel((x, y));
        let left = match dc.align & 6 {
            2 => at.0 - wide,
            6 => at.0 - wide / 2,
            _ => at.0,
        };
        let line = match dc.align & 24 {
            24 => at.1,
            8 => at.1 - down,
            _ => at.1 + up,
        };
        let mut area = Place::new(left - up, line - up, left + wide + up, line + down);
        let place = place.map(|r| dc.place(r.left, r.top, r.right, r.bottom).ordered());
        let mut clip = None;
        if let Some(place) = place {
            if options & 2 != 0 {
                p.fill(place, &Brush::Solid(dc.back));
                area = area.around(&place);
            }
            if options & 4 != 0 {
                clip = Some(p.clip.within(&place));
            }
        }
        let mut p = Painter { on: &mut *p.on, clip: clip.as_ref().unwrap_or(p.clip), code: COPY_PATTERN };
        if dc.opaque && options & 2 == 0 {
            p.fill(Place::new(left, line - up, left + wide, line + down), &Brush::Solid(dc.back));
        }
        let mut at = left;
        let mut unit = 0;
        for (ch, units) in characters(from) {
            if ch > ' ' {
                let letter = font::letter(look, ch);
                p.mask(at + letter.left, line + letter.top, letter.width, &letter.mask, dc.text);
            }
            at += steps[unit..(unit + units).min(steps.len())].iter().sum::<i32>();
            unit += units;
        }
        let thick = (i32::from(look.em) / 14).max(1);
        let ink = Brush::Solid(dc.text);
        if font.underline != 0 {
            p.fill(Place::sized(left, line + thick, wide, thick), &ink);
        }
        if font.strike != 0 {
            p.fill(Place::sized(left, line - i32::from(look.em) * 3 / 10, wide, thick), &ink);
        }
        dc.drawn(area)
    });
    if dc.align & 1 != 0 {
        let by = dc.map.back_size((wide, 0)).0;
        change(hdc, (), |dc| dc.at.0 += match dc.align & 6 { 2 => -by, 6 => 0, _ => by });
    }
    done
}
pub fn write_text(hdc: Word, x: i32, y: i32, from: &[u16]) -> bool {
    write(hdc, x, y, 0, None, from, None)
}
/// The program's text of so many units, or up to its zero.
pub fn units_of(at: *const u16, count: i32) -> Vec<u16> {
    if at.is_null() {
        return Vec::new();
    }
    if count < 0 { text::units(at) } else { (0..count as usize).map(|n| get(at.wrapping_add(n))).collect() }
}
pub fn units_of_a(at: *const u8, count: i32) -> Vec<u16> {
    if at.is_null() {
        return Vec::new();
    }
    let all = if count < 0 { text::bytes(at) } else { bytes(at, count as usize).to_vec() };
    alloc::string::String::from_utf8_lossy(&all).encode_utf16().collect()
}
pub extern "win64" fn text_out_a(hdc: Word, x: i32, y: i32, from: *const u8, count: i32) -> u32 {
    write_text(hdc, x, y, &units_of_a(from, count)).into()
}
pub extern "win64" fn text_out_w(hdc: Word, x: i32, y: i32, from: *const u16, count: i32) -> u32 {
    write_text(hdc, x, y, &units_of(from, count)).into()
}
#[allow(clippy::too_many_arguments)]
fn ext_text(hdc: Word, x: i32, y: i32, options: u32, place: *const Place, from: &[u16], given: usize, distances: *const i32) -> u32 {
    // ETO_GLYPH_INDEX: numbers of a font this has not.
    if options & 0x10 != 0 && !from.is_empty() {
        return 0;
    }
    let pairs = if options & 0x2000 != 0 { 2 } else { 1 };
    // Of bytes only if each is a character.
    let distances = (!distances.is_null() && given == from.len()).then(|| (0..from.len()).map(|n| get(distances.wrapping_add(n * pairs))).collect());
    write(hdc, x, y, options, (!place.is_null()).then(|| get(place)), from, distances).into()
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn ext_text_out_a(hdc: Word, x: i32, y: i32, options: u32, place: *const Place, from: *const u8, count: u32, distances: *const i32) -> u32 {
    ext_text(hdc, x, y, options, place, &units_of_a(from, count as i32), count as usize, distances)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn ext_text_out_w(hdc: Word, x: i32, y: i32, options: u32, place: *const Place, from: *const u16, count: u32, distances: *const i32) -> u32 {
    ext_text(hdc, x, y, options, place, &units_of(from, count as i32), count as usize, distances)
}
pub extern "win64" fn text_extent_a(hdc: Word, from: *const u8, count: i32, to: *mut Point) -> u32 {
    put(to, extent(hdc, &units_of_a(from, count)));
    change(hdc, 0, |_| 1)
}
pub extern "win64" fn text_extent_w(hdc: Word, from: *const u16, count: i32, to: *mut Point) -> u32 {
    put(to, extent(hdc, &units_of(from, count)));
    change(hdc, 0, |_| 1)
}
fn extent_ex(hdc: Word, from: &[u16], most: i32, fits: *mut i32, sums: *mut i32, to: *mut Point) -> u32 {
    let Some((dc, font, look)) = dc_look(hdc) else { return 0 };
    let from = &*shown(&font, from);
    let mut sum = 0;
    let mut count = 0;
    for (n, step) in steps(&dc, look, from).into_iter().enumerate() {
        sum += step;
        let wide = dc.map.back_size((sum, 0)).0;
        if !fits.is_null() && wide > most {
            break;
        }
        maybe(if sums.is_null() { sums } else { sums.wrapping_add(n) }, wide);
        count += 1;
    }
    maybe(fits, count);
    put(to, extent(hdc, from));
    1
}
pub extern "win64" fn text_extent_ex_a(hdc: Word, from: *const u8, count: i32, most: i32, fits: *mut i32, sums: *mut i32, to: *mut Point) -> u32 {
    extent_ex(hdc, &units_of_a(from, count), most, fits, sums, to)
}
pub extern "win64" fn text_extent_ex_w(hdc: Word, from: *const u16, count: i32, most: i32, fits: *mut i32, sums: *mut i32, to: *mut Point) -> u32 {
    extent_ex(hdc, &units_of(from, count), most, fits, sums, to)
}
/// Height, ascent, descent, leading, average and widest width.
pub fn metrics(hdc: Word) -> Option<([i32; 11], Font)> {
    let (dc, font, look) = dc_look(hdc)?;
    let (up, down) = font::height(look);
    let (average, widest) = font::widths(look);
    let tall = |v: i32| dc.map.back_size((0, v)).1;
    let wide = |v: i32| dc.map.back_size((v, 0)).0;
    let weight = if look.bold { 700 } else { 400 };
    Some(([tall(up + down), tall(up), tall(down), tall(up + down - i32::from(look.em)), 0, wide(average), wide(widest), weight, 0, 96, 96], Font { pitch: if look.fixed { 0x30 } else { 0x27 }, ..font }))
}
pub extern "win64" fn text_metrics_a(hdc: Word, to: *mut i32) -> u32 {
    let Some((words, font)) = metrics(hdc) else { return 0 };
    words.iter().enumerate().for_each(|(n, &v)| put(to.wrapping_add(n), v));
    let rest = [0x20, 0xff, b'?', b' ', font.italic, font.underline, font.strike, font.pitch, charset(&font)];
    room(to.wrapping_add(11).cast(), 9).copy_from_slice(&rest);
    1
}
pub extern "win64" fn text_metrics_w(hdc: Word, to: *mut i32) -> u32 {
    let Some((words, font)) = metrics(hdc) else { return 0 };
    words.iter().enumerate().for_each(|(n, &v)| put(to.wrapping_add(n), v));
    [0x20u16, 0xfffc, 0x3f, 0x20].iter().enumerate().for_each(|(n, &v)| put(to.wrapping_add(11).cast::<u16>().wrapping_add(n), v));
    room(to.wrapping_add(13).cast(), 5).copy_from_slice(&[font.italic, font.underline, font.strike, font.pitch, charset(&font)]);
    1
}
fn charset(font: &Font) -> u8 {
    if font.charset == 1 { 0 } else { font.charset }
}
pub extern "win64" fn text_charset(hdc: Word) -> u32 {
    dc_look(hdc).map_or(u32::MAX, |(_, font, _)| charset(&font).into())
}
pub extern "win64" fn char_widths_w(hdc: Word, first: u32, last: u32, to: *mut i32) -> u32 {
    let Some((dc, _, look)) = dc_look(hdc) else { return 0 };
    for ch in first..=last {
        let wide = font::advance(look, char::from_u32(ch).unwrap_or('\u{fffd}'));
        put(to.wrapping_add((ch - first) as usize), dc.map.back_size((wide, 0)).0);
    }
    1
}
pub extern "win64" fn abc_widths_w(hdc: Word, first: u32, last: u32, to: *mut [i32; 3]) -> u32 {
    let Some((dc, _, look)) = dc_look(hdc) else { return 0 };
    for ch in first..=last {
        let ch = char::from_u32(ch).unwrap_or('\u{fffd}');
        let (wide, letter) = (font::advance(look, ch), font::letter(look, ch));
        let widths = if letter.width == 0 { [0, wide, 0] } else { [letter.left, letter.width, wide - letter.left - letter.width] };
        let units = |v: i32| dc.map.back_size((v, 0)).0 * v.signum();
        put(to.wrapping_add((ch as u32 - first) as usize), widths.map(units));
    }
    1
}
struct Ways(Outline);
impl font::Pen for Ways {
    fn begin(&mut self, to: Point) {
        self.0.begin(to);
    }
    fn line(&mut self, to: Point) {
        self.0.line(to);
    }
    fn curve(&mut self, by: Point, to: Point) {
        self.0.curve(by, to);
    }
}
/// GLYPHMETRICS
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Metrics {
    width: u32,
    height: u32,
    at: Point,
    next: [i16; 2],
}
/// One letter: how large it is, its pixels or its outline, turned as `by` says.
pub extern "win64" fn glyph_w(hdc: Word, ch: u32, format: u32, metrics: *mut Metrics, bytes: u32, to: *mut u8, by: *const [i32; 4]) -> u32 {
    const WRONG: u32 = u32::MAX;
    let Some((_, _, look)) = dc_look(hdc) else { return WRONG };
    let ch = char::from_u32(ch).unwrap_or('\u{fffd}');
    let turn = if by.is_null() { [0x1_0000, 0, 0, 0x1_0000] } else { get(by) };
    let wide = font::advance(look, ch);
    let mut new = Metrics { width: 1, height: 1, at: (0, 0), next: [wide as i16, 0] };
    // Neither numbers of glyphs, which are letters here, nor fitting change it.
    let kind = format & 0x7f;
    let all: Vec<u8> = if matches!(kind, 2 | 3) {
        let mut upright = Ways(Outline::new(kind == 3));
        font::outline(look, ch, &mut upright);
        let Ways(upright) = upright;
        if let Some([left, bottom, right, top]) = upright.bounds {
            let (l, t) = (left >> 16, -(-top >> 16));
            new = Metrics { width: (-(-right >> 16) - l).max(1) as u32, height: (t - (bottom >> 16)).max(1) as u32, at: (l, t), ..new };
        }
        upright.turned(turn).iter().flat_map(|word| word.to_le_bytes()).collect()
    } else {
        // Pixels stand upright.
        if turn != [0x1_0000, 0, 0, 0x1_0000] {
            return WRONG;
        }
        let letter = font::letter(look, ch);
        let width = letter.width.max(0) as usize;
        if width > 0 {
            new = Metrics { width: width as u32, height: (letter.mask.len() / width) as u32, at: (letter.left, -letter.top), ..new };
        }
        match kind {
            0 => Vec::new(),
            1 => glyph::bits(&letter.mask, width),
            4 => glyph::greys(&letter.mask, width, 4),
            5 => glyph::greys(&letter.mask, width, 16),
            6 => glyph::greys(&letter.mask, width, 64),
            _ => return WRONG,
        }
    };
    maybe(metrics, new);
    if to.is_null() || bytes == 0 {
        return all.len() as u32;
    }
    if (bytes as usize) < all.len() {
        return WRONG;
    }
    room(to, all.len()).copy_from_slice(&all);
    all.len() as u32
}
/// The same for a letter of the code page, whose first byte may be a high one.
pub extern "win64" fn glyph_a(hdc: Word, ch: u32, format: u32, metrics: *mut Metrics, bytes: u32, to: *mut u8, by: *const [i32; 4]) -> u32 {
    let pair = [(ch >> 8) as u8, ch as u8, 0];
    let letter = text::narrow(pair[usize::from(pair[0] == 0)..].as_ptr()).chars().next().unwrap_or('\0');
    glyph_w(hdc, letter.into(), format, metrics, bytes, to, by)
}
pub extern "win64" fn text_face_a(hdc: Word, count: i32, to: *mut u8) -> i32 {
    let Some((_, font, _)) = dc_look(hdc) else { return 0 };
    let name = text::wide(font.face.as_ptr());
    if to.is_null() { name.len() as i32 + 1 } else { text::give_narrow(&name, to, count.max(0) as usize).min(count as u32) as i32 }
}
pub extern "win64" fn text_face_w(hdc: Word, count: i32, to: *mut u16) -> i32 {
    let Some((_, font, _)) = dc_look(hdc) else { return 0 };
    let name = text::wide(font.face.as_ptr());
    if to.is_null() { name.encode_utf16().count() as i32 + 1 } else { text::give_wide(&name, to, count.max(0) as usize).min(count as u32) as i32 }
}
/// The one family there is, by its own name.
pub extern "win64" fn enum_fonts_w(hdc: Word, from: *const Font, call: Word, with: Long, _flags: u32) -> i32 {
    let wanted = if from.is_null() { alloc::string::String::new() } else { text::wide(get(from).face.as_ptr()) };
    const NAME: &str = FAMILY;
    if !wanted.is_empty() && !wanted.eq_ignore_ascii_case(NAME) {
        return 1;
    }
    // ENUMLOGFONTEX: the font, its whole name, style and script.
    let mut font = [0u16; 46 + 64 + 32 + 32];
    let own = Font { height: -13, weight: 400, pitch: 0x22, face: face(NAME), ..Font::default() };
    room(font.as_mut_ptr().cast(), 92).copy_from_slice(bytes((&raw const own).cast(), 92));
    font[46..].iter_mut().zip(NAME.encode_utf16()).for_each(|(to, unit)| *to = unit);
    font[110..].iter_mut().zip("Regular".encode_utf16()).for_each(|(to, unit)| *to = unit);
    let screen = compatible_dc(hdc);
    let handle = new_font(own);
    select_object(screen, handle);
    let mut metrics = [0i32; 32];
    text_metrics_w(screen, metrics.as_mut_ptr());
    delete_dc(screen);
    delete_object(handle);
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(*const u16, *const i32, u32, Long) -> i32 = unsafe { mem::transmute(call) };
    call(font.as_ptr(), metrics.as_ptr(), 4, with)
}
pub extern "win64" fn enum_families_w(hdc: Word, name: *const u16, call: Word, with: Long) -> i32 {
    let font = Font { face: face(&text::wide(name)), ..Font::default() };
    enum_fonts_w(hdc, &font, call, with, 0)
}

pub extern "win64" fn enum_old_w(hdc: Word, name: *const u16, call: Word, with: Long) -> i32 {
    enum_families_w(hdc, name, call, with)
}
/// CHARSETINFO by a script, a code page or a font's bits.
pub extern "win64" fn charset_info(from: Word, to: *mut u32, by: u32) -> u32 {
    const KNOWN: [(u32, u32, u32); 14] = [
        (0, 1252, 0), (238, 1250, 1), (204, 1251, 2), (161, 1253, 3), (162, 1254, 4), (177, 1255, 5), (178, 1256, 6),
        (186, 1257, 7), (163, 1258, 8), (222, 874, 16), (128, 932, 17), (134, 936, 18), (129, 949, 19), (136, 950, 20),
    ];
    let found = KNOWN.iter().find(|&&(script, page, bit)| match by {
        1 => Word::from(script) == from,
        2 => Word::from(page) == from,
        // TCI_SRCFONTSIG: the code pages are after the four words of Unicode.
        3 => get((from as *const u32).wrapping_add(4)) & 1 << bit != 0,
        _ => false,
    });
    let Some(&(script, page, bit)) = found else {
        crate::thread::set_error(crate::files::error::INVALID_PARAMETER);
        return 0;
    };
    for (n, word) in [script, page, 0, 0, 0, 0, 1 << bit, 0].into_iter().enumerate() {
        put(to.wrapping_add(n), word);
    }
    1
}
/// What was drawn is shown at once.
pub extern "win64" fn flush() -> u32 {
    crate::window::show();
    1
}
pub extern "win64" fn no_batch(_count: u32) -> u32 {
    1
}
pub extern "win64" fn system_palette(_hdc: Word, first: u32, count: u32, to: *mut u32) -> u32 {
    palette_entries(STOCK_PALETTE, first, count, to)
}
/// `GetCharacterPlacementW`, of a text that is written from left to right in
/// the order it is stored. The number of a glyph is its letter here.
pub extern "win64" fn placement(hdc: Word, from: *const u16, count: i32, _most: i32, results: *mut u8, _flags: u32) -> u32 {
    let from = units_of(from, count);
    if results.is_null() {
        return 0;
    }
    // GCP_RESULTS: a size, six lists that may be none, how many and how many fit.
    let list = |n: usize| get(results.wrapping_add((1 + n) * WORD).cast::<Word>());
    let numbers = results.wrapping_add(7 * WORD).cast::<u32>();
    let room_ = from.len().min(get(numbers) as usize);
    let mut sums = vec![0; from.len()];
    let mut size = (0, 0);
    if extent_ex(hdc, &from, i32::MAX, core::ptr::null_mut(), sums.as_mut_ptr(), &mut size) == 0 {
        return 0;
    }
    for n in 0..room_ {
        let before = if n == 0 { 0 } else { sums[n - 1] };
        let to = |of: usize, each: usize| if list(of) == 0 { 0 } else { list(of) + (n * each) as Word };
        maybe(to(0, 2) as *mut u16, from[n]);
        maybe(to(1, 4) as *mut u32, n as u32);
        maybe(to(2, 4) as *mut i32, sums[n] - before);
        maybe(to(3, 4) as *mut i32, before);
        // GCPCLASS_LATIN
        maybe(to(4, 1) as *mut u8, 1);
        maybe(to(5, 2) as *mut u16, from[n]);
    }
    put(numbers, room_ as u32);
    put(numbers.wrapping_add(1), room_ as u32);
    (size.0 as u32 & 0xffff) | (size.1 as u32) << 16
}
