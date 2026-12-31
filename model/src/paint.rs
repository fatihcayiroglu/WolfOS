//! Drawing the desktop with a screen's own pixels (ADR-0445).
//!
//! The desktop is laid out in logical units; a screen shows them with more
//! or fewer pixels of its own. [`Painter`] draws logical shapes straight at
//! that resolution into one small tile of the screen at a time, so no buffer
//! is ever as large as a screen, and what is drawn twice as large has twice
//! the detail instead of larger squares.
//!
//! Text and signs are small patterns of points. At their own size they are
//! drawn point by point; at any other size the points become the joints of
//! strokes, whose edges are smoothed ([`Glyphs`]). Whole numbers only.

use crate::comfort::Edges;
use crate::fit::Fit;
use crate::font::{Filler, Font, Scale};
use crate::typeset::Typesetter;
use crate::display_viewport::{Area, Viewport};

pub mod shape;

/// How one screen shows its part of the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Map {
    view: Viewport,
    left: i32,
    top: i32,
}

impl Map {
    /// The screen shows the canvas from (`left`, `top`) as `view` says.
    pub const fn new(view: Viewport, left: i32, top: i32) -> Self {
        Self { view, left, top }
    }

    pub fn percent(&self) -> u16 {
        self.view.percent()
    }

    /// The first physical column of logical column `x`, which may lie
    /// outside the screen. A shape ends where the next one starts.
    pub fn x(&self, x: i32) -> i32 {
        self.view.pixel(x - self.left)
    }

    pub fn y(&self, y: i32) -> i32 {
        self.view.pixel(y - self.top)
    }

    /// The pixels of the screen that show any of a part of the canvas.
    pub fn area(&self, x: i32, y: i32, width: u32, height: u32) -> Option<Area> {
        let p = self.view.physical();
        let (x0, x1) = (self.x(x).max(0) as u32, self.x(x.saturating_add_unsigned(width)).clamp(0, p.width as i32) as u32);
        let (y0, y1) = (self.y(y).max(0) as u32, self.y(y.saturating_add_unsigned(height)).clamp(0, p.height as i32) as u32);
        (x0 < x1 && y0 < y1).then(|| Area { x: x0, y: y0, width: x1 - x0, height: y1 - y0 })
    }
}

/// A pattern of points: `rows` of up to 16 columns, the leftmost in the
/// highest of `cols` bits, drawn in a cell of `pitch` points.
#[derive(Clone, Copy, Debug)]
pub struct Pattern<'a> {
    pub rows: &'a [u16],
    pub cols: u8,
    pub pitch: (u8, u8),
}

/// Points a pattern holds at most: its key has a bit for each.
const POINTS: usize = 120;
/// Room for [`Glyphs`]: samples, for the most pixels one smoothed pattern
/// takes; smoothed pixels; and places, for as many patterns.
pub const SAMPLES: usize = 2 * 96 * 160;
pub const POOL: usize = 2 << 20;
pub const SLOTS: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    points: u128,
    /// The [`Edges`], as a number: no key is then made of other than zeros in
    /// memory nobody wrote yet.
    edges: u8,
    shape: (u8, u8, u8),
    size: (u16, u16),
}

/// Where a smoothed pattern is.
#[derive(Clone, Copy)]
pub struct Slot {
    key: Key,
    at: u32,
}

/// Smoothed patterns, kept by shape and size: a page of text needs each of
/// its characters worked out once.
pub struct Glyphs<'a> {
    slots: &'a mut [Option<Slot>],
    count: usize,
    used: usize,
    /// Sixteen samples of each pixel of the pattern being worked out.
    samples: &'a mut [u16],
    pool: &'a mut [u8],
    /// The fonts, for characters the patterns have no design of (ADR-0449).
    pub type_setter: Option<&'a mut Typesetter>,
    /// How what is drawn next is smoothed (ADR-0503).
    pub edges: Edges,
    /// Room for [`shape::COLUMNS`] columns of the land, which are the same
    /// each time it is drawn; without it they are worked out each time.
    pub land: Option<&'a mut [shape::Column]>,
}

impl<'a> Glyphs<'a> {
    /// In the caller's memory: `SLOTS`, `SAMPLES` and `POOL` long.
    pub fn new(slots: &'a mut [Option<Slot>], samples: &'a mut [u16], pool: &'a mut [u8]) -> Self {
        slots.fill(None);
        Self { slots, count: 0, used: 0, samples, pool, type_setter: None, edges: Edges::Grey, land: None }
    }

    /// The land's column `x` where it is `tall` high.
    fn column(&mut self, x: i32, tall: i32) -> shape::Column {
        let Some(kept) = self.land.as_deref_mut().and_then(|land| {
            let count = land.len();
            land.get_mut((x as usize).checked_rem(count)?)
        }) else { return shape::Column::new(x, tall) };
        if !kept.is(x, tall) {
            *kept = shape::Column::new(x, tall);
        }
        *kept
    }

    /// How much of each of `width` x `height` pixels the pattern covers, in
    /// 255ths, or of each of its stripes; none for a pattern or size that cannot be kept.
    fn mask(&mut self, pattern: Pattern<'_>, width: u32, height: u32) -> Option<&[u8]> {
        let size = width as usize * height as usize;
        let cols = usize::from(pattern.cols);
        if size == 0 || size > self.samples.len() || size * parts(self.edges) > self.pool.len() || cols == 0 || cols > 16 || cols * pattern.rows.len() > POINTS
            || pattern.pitch.0 < pattern.cols || usize::from(pattern.pitch.1) < pattern.rows.len()
        {
            return None;
        }
        let points = pattern.rows.iter().fold(0u128, |bits, &row| bits << cols | u128::from(row & ((1u32 << cols) - 1) as u16));
        let key = Key {
            points,
            edges: self.edges as u8,
            shape: (pattern.cols, pattern.pitch.0, pattern.pitch.1),
            size: (width as u16, height as u16),
        };
        let edges = self.edges;
        self.kept(key, |samples, mask| {
            smooth(pattern, width, height, &mut samples[..size]);
            if edges != Edges::Grey {
                return stripes(&samples[..size], width as usize, mask, edges);
            }
            for (out, samples) in mask.iter_mut().zip(samples) {
                *out = (samples.count_ones() * 255 / 16) as u8;
            }
        })
    }

    /// The mask of `key`, made if it is not there. Its size is at most
    /// [`SAMPLES`] pixels, and not none.
    fn kept(&mut self, key: Key, make: impl FnOnce(&mut [u16], &mut [u8])) -> Option<&[u8]> {
        let size = usize::from(key.size.0) * usize::from(key.size.1) * if key.edges == Edges::Grey as u8 { 1 } else { 3 };
        let mut at = self.place(&key);
        if self.slots[at].is_none() {
            if self.used + size > self.pool.len() || self.count >= self.slots.len() * 3 / 4 {
                self.slots.fill(None);
                (self.count, self.used) = (0, 0);
                at = self.place(&key);
            }
            let from = self.used;
            make(self.samples, &mut self.pool[from..from + size]);
            self.slots[at] = Some(Slot { key, at: from as u32 });
            self.used += size;
            self.count += 1;
        }
        let from = self.slots[at]?.at as usize;
        Some(&self.pool[from..from + size])
    }

    /// Where a key is, or the free place it goes to.
    fn place(&self, key: &Key) -> usize {
        let folded = (key.points as u64) ^ (key.points >> 61) as u64
            ^ u64::from(key.size.0) << 48 ^ u64::from(key.size.1) << 32 ^ u64::from(key.shape.0) << 56 ^ u64::from(key.edges) << 44;
        let mut at = (folded.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) as usize % self.slots.len();
        while self.slots[at].is_some_and(|slot| slot.key != *key) {
            at = (at + 1) % self.slots.len();
        }
        at
    }
}

/// Bytes of a mask for each pixel.
const fn parts(edges: Edges) -> usize {
    if matches!(edges, Edges::Grey) { 1 } else { 3 }
}

/// How much of each pixel's stripes a pattern covers, from the samples of its
/// pixels: a stripe tells what is within half a pixel of its middle, so that
/// the three together are as light as the pixel was.
fn stripes(samples: &[u16], width: usize, mask: &mut [u8], edges: Edges) {
    for (row, out) in samples.chunks_exact(width).zip(mask.chunks_exact_mut(3 * width)) {
        // Samples covered, of four, in a column that may lie outside.
        let column = |at: isize| usize::try_from(at).ok().and_then(|at| row.get(at / 4).map(|bits| (bits >> (at % 4) & 0x1111).count_ones())).unwrap_or(0);
        for (n, out) in out.chunks_exact_mut(3).enumerate() {
            let at = |by: isize| column(4 * n as isize + by);
            let left = at(-2) + 3 * (at(-1) + at(0) + at(1)) + 2 * at(2);
            let right = 2 * at(1) + 3 * (at(2) + at(3) + at(4)) + at(5);
            let middle = 3 * (at(0) + at(1) + at(2) + at(3));
            let [left, middle, right] = [left, middle, right].map(|sum| (sum * 255 / 48) as u8);
            out.copy_from_slice(&if edges == Edges::Rgb { [left, middle, right] } else { [right, middle, left] });
        }
    }
}

/// The same from how much of each third of a pixel is covered.
fn thirds(mask: &mut [u8], width: usize, edges: Edges) {
    for row in mask.chunks_exact_mut(3 * width) {
        let mut before = 0;
        for n in 0..row.len() {
            let (own, after) = (row[n], row.get(n + 1).copied().unwrap_or(0));
            row[n] = ((u32::from(before) + u32::from(own) + u32::from(after)) / 3) as u8;
            before = own;
        }
        if edges == Edges::Bgr {
            row.chunks_exact_mut(3).for_each(<[u8]>::reverse);
        }
    }
}

/// Sixteenths of a pixel.
const FINE: i32 = 16;

/// Mark the samples of each pixel that a pattern's strokes cover. Points
/// next to each other are joined, across corners only where nothing else
/// joins them. Strokes are a whole number of pixels wide and lie on whole
/// pixels, so upright ones have hard edges.
fn smooth(pattern: Pattern<'_>, width: u32, height: u32, samples: &mut [u16]) {
    samples.fill(0);
    let (across, down) = (u32::from(pattern.pitch.0), u32::from(pattern.pitch.1));
    // Half a pixel more makes the stroke wider only while it is thin.
    let unit = (width * 10 / across).min(height * 10 / down);
    let thick = ((unit + if unit < 20 { 5 } else { 4 }) / 10).max(1) as i32;
    let centre = |n: usize, all: u32, count: u32| {
        ((n as u32 * all + count / 2) / count) as i32 * FINE + thick * FINE / 2
    };
    let lit = |row: usize, col: usize| {
        col < usize::from(pattern.cols)
            && pattern.rows.get(row).is_some_and(|bits| bits & 1 << (usize::from(pattern.cols) - 1 - col) != 0)
    };
    let mut line = |a: (usize, usize), b: (usize, usize)| {
        let point = |(row, col)| (centre(col, width, across), centre(row, height, down));
        stroke(point(a), point(b), thick, width, height, samples);
    };
    for row in 0..pattern.rows.len() {
        for col in 0..usize::from(pattern.cols) {
            if !lit(row, col) {
                continue;
            }
            let here = (row, col);
            let (right, below) = (lit(row, col + 1), lit(row + 1, col));
            line(here, here);
            if right {
                line(here, (row, col + 1));
            }
            if below {
                line(here, (row + 1, col));
            }
            if !right && !below && lit(row + 1, col + 1) {
                line(here, (row + 1, col + 1));
            }
            if col > 0 && !below && !lit(row, col - 1) && lit(row + 1, col - 1) {
                line(here, (row + 1, col - 1));
            }
        }
    }
}

/// Mark what a stroke from `a` to `b` covers: round at its ends, or square
/// where it is too thin for that and runs straight.
fn stroke(a: (i32, i32), b: (i32, i32), thick: i32, width: u32, height: u32, samples: &mut [u16]) {
    let half = thick * FINE / 2;
    let square = thick < 3 && (a.0 == b.0 || a.1 == b.1);
    let (x0, x1) = (a.0.min(b.0) - half, a.0.max(b.0) + half);
    let (y0, y1) = (a.1.min(b.1) - half, a.1.max(b.1) + half);
    let (dx, dy) = (i64::from(b.0 - a.0), i64::from(b.1 - a.1));
    let long = dx * dx + dy * dy;
    let reach = i64::from(half) * i64::from(half);
    let inside = |x: i32, y: i32| {
        if square {
            return (x0..x1).contains(&x) && (y0..y1).contains(&y);
        }
        let (px, py) = (i64::from(x - a.0), i64::from(y - a.1));
        let along = px * dx + py * dy;
        if along <= 0 {
            px * px + py * py <= reach
        } else if along >= long {
            let (qx, qy) = (i64::from(x - b.0), i64::from(y - b.1));
            qx * qx + qy * qy <= reach
        } else {
            let off = px * dy - py * dx;
            off * off <= reach * long
        }
    };
    let pixels = |from: i32, to: i32, all: u32| from.div_euclid(FINE).max(0)..(to + FINE - 1).div_euclid(FINE).min(all as i32);
    for y in pixels(y0, y1, height) {
        for x in pixels(x0, x1, width) {
            let sample = &mut samples[(y as u32 * width + x as u32) as usize];
            for n in 0..16 {
                if inside(x * FINE + 2 + 4 * (n & 3), y * FINE + 2 + 4 * (n >> 2)) {
                    *sample |= 1 << n;
                }
            }
        }
    }
}

/// Part of the screen, from its first to past its last pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Span {
    fn within(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    fn empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
}

/// How much of the tile being painted a window covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Covers {
    Nothing,
    Some,
    All,
}

/// A window's units as large as the canvas's.
const FULL: u32 = 10_000;

/// Where a `Painter` draws, and how.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    origin: (i32, i32),
    clip: Span,
    small: u16,
    strength: u8,
    zoom: u32,
}

/// Draws into one tile of a screen: `area`'s pixels, row after row without
/// gaps. Nothing is drawn outside it, nor outside the window it is at.
pub struct Painter<'a, 'g> {
    pixels: &'a mut [u32],
    map: Map,
    tile: Span,
    /// The window's corner on the canvas, its pixels, and what may be drawn
    /// of them.
    origin: (i32, i32),
    /// How large the window's own units are, in 10,000ths of the canvas's:
    /// its zoom, and how small the picture of it is, both in percent.
    zoom: u32,
    small: u16,
    window: Span,
    clip: Span,
    /// How much of what is drawn shows, in 255ths.
    strength: u8,
    glyphs: &'a mut Glyphs<'g>,
}

impl<'a, 'g> Painter<'a, 'g> {
    /// None unless `pixels` holds the whole of `area`.
    pub fn new(pixels: &'a mut [u32], map: Map, area: Area, glyphs: &'a mut Glyphs<'g>) -> Option<Self> {
        let count = usize::try_from(u64::from(area.width) * u64::from(area.height)).ok()?;
        let end = |from: u32, len: u32| from.checked_add(len).and_then(|end| i32::try_from(end).ok());
        let tile = Span {
            x0: area.x as i32, y0: area.y as i32, x1: end(area.x, area.width)?, y1: end(area.y, area.height)?,
        };
        (pixels.len() >= count && !tile.empty()).then_some(Self { pixels, map, tile, origin: (0, 0), zoom: FULL, small: 100, window: tile, clip: tile, strength: 255, glyphs })
    }

    fn span(&self, x: i32, y: i32, width: u32, height: u32) -> Span {
        Span {
            x0: self.map.x(x),
            y0: self.map.y(y),
            x1: self.map.x(x.saturating_add_unsigned(width)),
            y1: self.map.y(y.saturating_add_unsigned(height)),
        }
    }

    /// The first pixel of the window's unit `at`, across from `corner`, the
    /// window's place on the screen in units of the canvas.
    fn pixel(&self, corner: i32, at: i32) -> i32 {
        let fine = i64::from(corner) * i64::from(FULL) + i64::from(at) * i64::from(self.zoom);
        -((-fine * i64::from(self.map.view.percent())).div_euclid(100 * i64::from(FULL))) as i32
    }

    fn x(&self, x: i32) -> i32 {
        self.pixel(self.origin.0 - self.map.left, x)
    }

    fn y(&self, y: i32) -> i32 {
        self.pixel(self.origin.1 - self.map.top, y)
    }

    /// The window's unit that a pixel shows: [`Self::pixel`] back.
    fn unit(&self, corner: i32, at: i32) -> i32 {
        let percent = i64::from(self.map.view.percent());
        (i64::from(at) * 100 * i64::from(FULL) - i64::from(corner) * i64::from(FULL) * percent).div_euclid(percent * i64::from(self.zoom)) as i32
    }

    /// `length` of the window's units in whole pixels.
    fn length(&self, length: u32) -> u32 {
        (u64::from(length) * u64::from(self.map.view.percent()) * u64::from(self.zoom) / (100 * u64::from(FULL))) as u32
    }

    /// A part of the window, in its units.
    fn part(&self, x: i32, y: i32, width: u32, height: u32) -> Span {
        Span {
            x0: self.x(x),
            y0: self.y(y),
            x1: self.x(x.saturating_add_unsigned(width)),
            y1: self.y(y.saturating_add_unsigned(height)),
        }
    }

    /// How much of the tile a window on the canvas covers.
    pub fn covers(&self, x: i32, y: i32, width: u32, height: u32) -> Covers {
        let clip = self.span(x, y, width, height).within(self.tile);
        if clip.empty() { Covers::Nothing } else if clip == self.tile { Covers::All } else { Covers::Some }
    }

    /// Draw in the window at (`x`, `y`) of the canvas from here on: its
    /// corner is (0, 0) for everything below, and nothing leaves it.
    pub fn enter(&mut self, x: i32, y: i32, width: u32, height: u32) {
        (self.origin, self.zoom, self.small, self.strength) = ((x, y), FULL, 100, 255);
        self.window = self.span(x, y, width, height);
        self.clip = self.window.within(self.tile);
    }

    /// Move (0, 0) to a place of the canvas, within the window entered.
    pub fn start_at(&mut self, x: i32, y: i32) {
        self.origin = (x, y);
    }

    /// Leave what is outside of a part of the canvas as it is, until another
    /// window is entered.
    pub fn only(&mut self, x: i32, y: i32, width: u32, height: u32) {
        self.clip = self.span(x, y, width, height).within(self.clip);
    }

    /// Draw in a part of the window that was entered, given in its units at 100%,
    /// as if that were a window: also in a picture of it.
    pub fn enter_part(&mut self, x: i32, y: i32, width: u32, height: u32) {
        let (window, small, strength) = (self.clip, self.small, self.strength);
        let sized = |v: i32| v * i32::from(small) / 100;
        let (left, top) = (self.origin.0 + sized(x), self.origin.1 + sized(y));
        self.enter(left, top, sized(width as i32) as u32, sized(height as i32) as u32);
        self.clip = self.clip.within(window);
        self.shrink(small);
        self.strength(strength);
    }

    /// Where it draws now, to go back to after drawing in a part of it.
    pub fn place(&self) -> Place {
        Place { origin: self.origin, clip: self.clip, small: self.small, strength: self.strength, zoom: self.zoom }
    }

    pub fn back_to(&mut self, place: Place) {
        (self.origin, self.clip, self.small, self.strength, self.zoom) = (place.origin, place.clip, place.small, place.strength, place.zoom);
    }

    /// Let what is under text and shapes drawn next show through them.
    pub fn strength(&mut self, strength: u8) {
        self.strength = strength;
    }

    /// Make the units of the window entered `percent` as large, so what is
    /// drawn next is too, with the detail of its size (ADR-0455).
    pub fn zoom(&mut self, percent: u16) {
        self.zoom = u32::from(percent.max(1)) * u32::from(self.small);
    }

    /// Draw what the window entered has `percent` as large from here on,
    /// whatever its own zoom is: a picture of another window (ADR-0495).
    pub fn shrink(&mut self, percent: u16) {
        self.small = percent.max(1);
        self.zoom(100);
    }

    /// Fill the whole tile.
    pub fn clear(&mut self, colour: u32) {
        let (w, h) = ((self.tile.x1 - self.tile.x0) as usize, (self.tile.y1 - self.tile.y0) as usize);
        self.pixels[..w * h].fill(colour);
    }

    /// The columns of the window, `size` units each, that the tile shows any
    /// of, and its rows.
    pub fn cells(&self, size: (u32, u32)) -> (core::ops::Range<usize>, core::ops::Range<usize>) {
        if self.clip.empty() {
            return (0..0, 0..0);
        }
        let cell = |v: i32, size: u32| (v.max(0) as u32 / size) as usize;
        let column = |x| cell(self.unit(self.origin.0 - self.map.left, x), size.0);
        let row = |y| cell(self.unit(self.origin.1 - self.map.top, y), size.1);
        (column(self.clip.x0)..column(self.clip.x1 - 1) + 1, row(self.clip.y0)..row(self.clip.y1 - 1) + 1)
    }

    fn row_mut(&mut self, y: i32, x0: i32, x1: i32) -> &mut [u32] {
        let width = (self.tile.x1 - self.tile.x0) as usize;
        let row = (y - self.tile.y0) as usize * width;
        &mut self.pixels[row + (x0 - self.tile.x0) as usize..row + (x1 - self.tile.x0) as usize]
    }

    /// Fill a part of the window; a line one unit wide is at least one pixel
    /// wide, so that none is lost where the scale is below 100%.
    pub fn fill(&mut self, x: i32, y: i32, width: u32, height: u32, colour: u32) {
        let mut part = self.part(x, y, width, height);
        if width != 0 && height != 0 {
            // Its own first pixel, or at the window's far edge the last one.
            if part.x0 == part.x1 {
                part.x0 -= i32::from(part.x0 == self.window.x1);
                part.x1 = part.x0 + 1;
            }
            if part.y0 == part.y1 {
                part.y0 -= i32::from(part.y0 == self.window.y1);
                part.y1 = part.y0 + 1;
            }
        }
        let part = part.within(self.clip);
        if part.empty() {
            return;
        }
        let strength = u32::from(self.strength);
        for row in part.y0..part.y1 {
            let pixels = self.row_mut(row, part.x0, part.x1);
            match strength {
                255 => pixels.fill(colour),
                _ => mix_all(colour, pixels, strength),
            }
        }
    }

    /// Draw the edge of a part of the window, inside it, as wide on every
    /// side: one unit, and at least one pixel.
    pub fn outline(&mut self, x: i32, y: i32, width: u32, height: u32, colour: u32) {
        let whole = self.part(x, y, width, height);
        let thick = self.length(1).max(1) as i32;
        for side in [
            Span { y1: whole.y0 + thick, ..whole }, Span { y0: whole.y1 - thick, ..whole },
            Span { x1: whole.x0 + thick, ..whole }, Span { x0: whole.x1 - thick, ..whole },
        ] {
            let side = side.within(whole).within(self.clip);
            for row in side.y0..side.y1.max(side.y0) {
                if side.x0 < side.x1 {
                    self.row_mut(row, side.x0, side.x1).fill(colour);
                }
            }
        }
    }

    /// Draw a pattern's points in `colour` over what is there, in the cell
    /// at (`x`, `y`) of `width` x `height` units.
    #[allow(clippy::too_many_arguments)]
    pub fn pattern(&mut self, x: i32, y: i32, width: u32, height: u32, pattern: Pattern<'_>, colour: u32) {
        let (left, top) = (self.x(x), self.y(y));
        let (w, h) = (self.length(width), self.length(height));
        let part = Span { x0: left, y0: top, x1: left + w as i32, y1: top + h as i32 }.within(self.clip);
        if part.empty() {
            return;
        }
        let tile_width = (self.tile.x1 - self.tile.x0) as usize;
        let first = |row: i32| (row - self.tile.y0) as usize * tile_width + (part.x0 - self.tile.x0) as usize;
        let count = (part.x1 - part.x0) as usize;
        // Its own size, or one with a pixel or more less than it has points.
        let (cols, rows) = (u32::from(pattern.pitch.0), u32::from(pattern.pitch.1));
        if (w, h) == (cols, rows) {
            for row in part.y0..part.y1 {
                let Some(&bits) = pattern.rows.get((row - top) as usize) else { break };
                let at = first(row);
                for (n, pixel) in self.pixels[at..at + count].iter_mut().enumerate() {
                    let col = (part.x0 - left) as u32 + n as u32;
                    if col < u32::from(pattern.cols) && bits & 1 << (u32::from(pattern.cols) - 1 - col) != 0 {
                        *pixel = if self.strength == 255 { colour } else { mix(colour, *pixel, self.strength.into()) };
                    }
                }
            }
            return;
        }
        let edges = self.glyphs.edges;
        let Some(mask) = self.glyphs.mask(pattern, w, h) else { return };
        cover(self.pixels, tile_width, self.tile, (left, top, w), part, (mask, edges), (colour, self.strength));
    }

    /// How large the screen shows the canvas, in percent.
    pub fn percent(&self) -> u16 {
        self.map.percent()
    }

    /// The typesetter, to draw with here, if there is one. It goes back with
    /// [`Self::put_typesetter`].
    pub fn take_typesetter(&mut self) -> Option<&'g mut Typesetter> {
        self.glyphs.type_setter.take()
    }

    pub fn put_typesetter(&mut self, setter: &'g mut Typesetter) {
        self.glyphs.type_setter = Some(setter);
    }

    /// Pixels of a unit, in 256ths, and where a place in the window is, in
    /// 256ths of a pixel across and pixels down.
    pub(crate) fn fine(&self, x: i32, y: i32) -> (i32, (i32, i32)) {
        let scale = i64::from(self.map.view.percent()) * i64::from(self.zoom);
        ((scale * 256 / (100 * i64::from(FULL))) as i32, (self.x(x) * 256, self.y(y)))
    }

    /// Whether the tile shows any of these rows of pixels.
    pub(crate) fn shows(&self, top: i32, bottom: i32) -> bool {
        !self.clip.empty() && top < self.clip.y1 && bottom > self.clip.y0
    }

    /// Draw a glyph's outline, its origin at `x` (in 256ths of a pixel) and
    /// `y`, only in the rows from `rows.0` to before `rows.1`. `area` is
    /// what [`Fit::pixels`] says of it, and `part` how strong it is, of 255.
    pub(crate) fn outline_glyph(
        &mut self, font: (u8, &Font<'_>), glyph: u16, scale: Scale, area: (i32, i32, u32, u32), (x, y): (i32, i32), rows: (i32, i32),
        cells: &mut [i32], (colour, part): (u32, u8),
    ) {
        // The stripes next to it tell a third of a pixel of it too.
        let mut edges = self.glyphs.edges;
        let area = if edges == Edges::Grey { area } else { (area.0 - 1, area.1, area.2 + 2, area.3) };
        let (left, top) = (x.div_euclid(256) + area.0, y + area.1);
        let shown = Span { x0: left, y0: top.max(rows.0), x1: left + area.2 as i32, y1: (top + area.3 as i32).min(rows.1) }.within(self.clip);
        if shown.empty() || area.2.max(area.3) > 1 << 12 || area.2 as usize * area.3 as usize > SAMPLES.min(self.glyphs.pool.len() / 3) {
            return;
        }
        if crate::font::cells(3 * area.2, area.3) > cells.len() {
            edges = Edges::Grey;
        }
        let key = Key { points: glyph_key(glyph, scale), edges: edges as u8, shape: (0xff, font.0, 0), size: (area.2 as u16, area.3 as u16) };
        let made = self.glyphs.kept(key, |_, mask| {
            mask.fill(0);
            let fit = Fit::new(font.1, glyph, scale);
            let filler = if edges == Edges::Grey { Filler::new(cells, area, fit) } else { Filler::thirds(cells, area, fit) };
            if let Some(mut filler) = filler {
                // A damaged outline shows as far as it goes.
                let _ = font.1.draw(glyph, &mut filler);
                filler.finish(mask);
            }
            if edges != Edges::Grey {
                thirds(mask, area.2 as usize, edges);
            }
        });
        let Some(mask) = made else { return };
        let tile_width = (self.tile.x1 - self.tile.x0) as usize;
        let strength = (u32::from(self.strength) * u32::from(part) / 255) as u8;
        cover(self.pixels, tile_width, self.tile, (left, top, area.2), shown, (mask, edges), (colour, strength));
    }

    /// Show an image in `width` x `height` units from the window's corner. It
    /// has `detail` pixels to a hundred units ([`detailed`]); where the
    /// screen has as many, they are copied. A pixel of the screen that shows
    /// parts of several of the image's gets their average, by how much it
    /// shows of each.
    pub fn image(&mut self, width: u32, height: u32, detail: u16, texels: &[u32]) {
        let (whole, own) = (self.part(0, 0, width, height), self.zoom == FULL);
        let (width, height) = (detailed(width, detail), detailed(height, detail));
        if texels.len() < width as usize * height as usize || self.clip.empty() || width == 0 || height == 0 {
            return;
        }
        let part = whole.within(self.clip);
        let percent = i32::from(self.map.view.percent());
        if own && percent == i32::from(detail) {
            // The window may begin within a pixel and be one more or less.
            for row in part.y0..part.y1 {
                let line = ((row - whole.y0) as u32).min(height - 1) as usize * width as usize;
                let texels = &texels[line..line + width as usize];
                for (at, pixel) in self.row_mut(row, part.x0, part.x1).iter_mut().enumerate() {
                    *pixel = texels[((part.x0 - whole.x0) as usize + at).min(width as usize - 1)];
                }
            }
            return;
        }
        if own && detail == 100 && percent % 100 == 0 {
            // Whole squares: nothing to average.
            let n = percent / 100;
            for row in part.y0..part.y1 {
                let line = ((row - whole.y0) / n) as usize * width as usize;
                let texels = &texels[line..line + width as usize];
                for (at, pixel) in self.row_mut(row, part.x0, part.x1).iter_mut().enumerate() {
                    *pixel = texels[(part.x0 - whole.x0 + at as i32) as usize / n as usize];
                }
            }
            return;
        }
        // Which texels a pixel shows, and how much of each, in 256ths.
        let shows = |at: i32, all: i32, count: u32| {
            let from = i64::from(at) * i64::from(count) * 256 / i64::from(all);
            let to = ((i64::from(at) + 1) * i64::from(count) * 256 / i64::from(all)).max(from + 1);
            (from as u32, (to as u32).min(count * 256))
        };
        for row in part.y0..part.y1 {
            let (y0, y1) = shows(row - whole.y0, whole.y1 - whole.y0, height);
            for (at, pixel) in self.row_mut(row, part.x0, part.x1).iter_mut().enumerate() {
                let (x0, x1) = shows(part.x0 - whole.x0 + at as i32, whole.x1 - whole.x0, width);
                *pixel = average(texels, width, (x0, x1), (y0, y1));
            }
        }
    }
}

/// The pixels of an image that has `detail` of them to a hundred units, for
/// so many units.
pub const fn detailed(units: u32, detail: u16) -> u32 {
    (units as u64 * detail as u64).div_ceil(100) as u32
}

/// What tells a glyph of a font at a scale from others.
pub(crate) fn glyph_key(glyph: u16, scale: Scale) -> u128 {
    u128::from(glyph) << 80 | u128::from(scale.across) << 48 | u128::from(scale.down) << 16 | u128::from(scale.fit) << 8 | u128::from(scale.shift)
}

/// Draw the `part` of a mask at (`left`, `top`), `width` pixels wide, that a
/// tile shows, or of one with a byte for each stripe.
fn cover(pixels: &mut [u32], tile_width: usize, tile: Span, (left, top, width): (i32, i32, u32), part: Span, (mask, edges): (&[u8], Edges), (colour, strength): (u32, u8)) {
    let count = (part.x1 - part.x0) as usize;
    if edges != Edges::Grey {
        for row in part.y0..part.y1 {
            let from = (row - top) as usize * width as usize + (part.x0 - left) as usize;
            let at = (row - tile.y0) as usize * tile_width + (part.x0 - tile.x0) as usize;
            for (pixel, cover) in pixels[at..at + count].iter_mut().zip(mask[3 * from..3 * (from + count)].chunks_exact(3)) {
                *pixel = match (cover, strength) {
                    ([0, 0, 0], _) => continue,
                    ([255, 255, 255], 255) => colour,
                    _ => mix_each(colour, *pixel, [cover[0], cover[1], cover[2]].map(|cover| u32::from(cover) * u32::from(strength) / 255)),
                };
            }
        }
        return;
    }
    for row in part.y0..part.y1 {
        let from = (row - top) as usize * width as usize + (part.x0 - left) as usize;
        let at = (row - tile.y0) as usize * tile_width + (part.x0 - tile.x0) as usize;
        for (pixel, &cover) in pixels[at..at + count].iter_mut().zip(&mask[from..from + count]) {
            match (cover, strength) {
                (0, _) => {}
                (255, 255) => *pixel = colour,
                _ => *pixel = mix(colour, *pixel, u32::from(cover) * u32::from(strength) / 255),
            }
        }
    }
}

/// The average of an image's pixels over a part of it given in 256ths.
fn average(texels: &[u32], width: u32, (x0, x1): (u32, u32), (y0, y1): (u32, u32)) -> u32 {
    let (cols, rows) = (x0 / 256..x1.div_ceil(256), y0 / 256..y1.div_ceil(256));
    if cols.len() == 1 && rows.len() == 1 {
        return texels[(rows.start * width + cols.start) as usize];
    }
    let share = |n: u32, from: u32, to: u32| u64::from(to.min((n + 1) * 256) - from.max(n * 256));
    let (mut sums, mut all) = ([0u64; 3], 0u64);
    for row in rows {
        let down = share(row, y0, y1);
        for col in cols.clone() {
            let weight = down * share(col, x0, x1);
            let texel = texels[(row * width + col) as usize];
            all += weight;
            for (sum, shift) in sums.iter_mut().zip([16, 8, 0]) {
                *sum += weight * u64::from(texel >> shift & 0xff);
            }
        }
    }
    let [r, g, b] = sums.map(|sum| ((sum + all / 2) / all) as u32);
    0xff00_0000 | r << 16 | g << 8 | b
}

/// `covers` 255ths of `over`'s red, green and blue, the rest of `under`.
fn mix_each(over: u32, under: u32, covers: [u32; 3]) -> u32 {
    [16, 8, 0].into_iter().zip(covers).fold(0xff00_0000, |all, (shift, cover)| all | (mix(over >> shift & 0xff, under >> shift & 0xff, cover) & 0xff) << shift)
}

/// `cover` 255ths of `over`, the rest of `under`.
#[inline]
pub fn mix(over: u32, under: u32, cover: u32) -> u32 {
    Over::new(over, cover).on(under)
}

/// The same for each of `pixels`.
fn mix_all(over: u32, pixels: &mut [u32], cover: u32) {
    let over = Over::new(over, cover);
    for pixel in pixels {
        *pixel = over.on(*pixel);
    }
}

/// A part of a colour to be put over others: red and blue are worked out at
/// once, each in half of a number, with no carry between them.
#[derive(Clone, Copy)]
struct Over {
    red_blue: u32,
    green: u32,
    rest: u32,
}

impl Over {
    #[inline]
    fn new(colour: u32, cover: u32) -> Self {
        Self { red_blue: (colour & 0xff_00ff) * cover + 0x7f_007f, green: (colour >> 8 & 0xff) * cover + 0x7f, rest: 255 - cover }
    }

    #[inline]
    fn on(self, under: u32) -> u32 {
        // A 255th, exactly, of all that can be here.
        let red_blue = (under & 0xff_00ff) * self.rest + self.red_blue;
        let red_blue = (red_blue + 0x1_0001 + (red_blue >> 8 & 0xff_00ff)) >> 8 & 0xff_00ff;
        let green = (under >> 8 & 0xff) * self.rest + self.green;
        let green = (green + 1 + (green >> 8)) & 0xff00;
        0xff00_0000 | red_blue | green
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_colours_are_mixed_to_the_nearest() {
        for cover in 0..=255u32 {
            for (a, b) in (0..=255u32).flat_map(|a| [0, 1, 7, 127, 128, 200, 254, 255].map(|b| (a, b))) {
                let part = |a: u32, b: u32| (a * cover + b * (255 - cover) + 127) / 255;
                let want = 0xff00_0000 | part(a, b) << 16 | part(b, a) << 8 | part(255 - a, b);
                assert_eq!(mix(a << 16 | b << 8 | (255 - a), b << 16 | a << 8 | b, cover), want, "{cover} {a} {b}");
            }
        }
    }

    #[test]
    fn stripes_tell_thirds_of_a_pixel_and_are_as_light_as_the_pixel() {
        // One pixel wide and four, the second all covered.
        let mut mask = [0; 12];
        stripes(&[0, 0xffff, 0, 0], 4, &mut mask, Edges::Rgb);
        assert_eq!(mask, [0, 0, 85, 170, 255, 170, 85, 0, 0, 0, 0, 0]);
        let mut other = [0; 12];
        stripes(&[0, 0xffff, 0, 0], 4, &mut other, Edges::Bgr);
        assert_eq!(other, [85, 0, 0, 170, 255, 170, 0, 0, 85, 0, 0, 0]);
        // The same from thirds.
        let mut wide = [0, 0, 0, 255, 255, 255, 0, 0, 0, 0, 0, 0];
        thirds(&mut wide, 4, Edges::Rgb);
        assert_eq!(wide, mask);
        // The colour's sum is that of whole pixels.
        assert_eq!(mask.iter().map(|&c| u32::from(c)).sum::<u32>(), 3 * 255);
        assert_eq!(mix_each(0xff10_2030, 0xffff_8000, [255, 0, 255]), 0xff10_8030);
        assert_eq!(Edges::Rgb.turned(crate::screen_setup::Turn::Half), Edges::Bgr);
        assert_eq!(Edges::Rgb.turned(crate::screen_setup::Turn::Quarter), Edges::Grey);
    }

    #[test]
    fn letters_drawn_by_stripes_are_the_same_letters() {
        use crate::font::tests::font_with;
        let view = Viewport::scaled(800, 600, 100).unwrap();
        let area = Area { x: 0, y: 0, width: 100, height: 60 };
        let font = font_with('W');
        let drawn = |edges: Edges, pattern: bool| {
            let mut glyphs = glyphs();
            glyphs.edges = edges;
            let mut pixels = vec![0xff00_0000; 6000];
            let mut painter = Painter::new(&mut pixels, Map::new(view, 0, 0), area, &mut glyphs).unwrap();
            if pattern {
                painter.pattern(10, 10, 24, 40, Pattern { rows: &[0b10001, 0b01010, 0b00100, 0b01010, 0b10001], cols: 5, pitch: (6, 10) }, 0xffff_ffff);
            } else {
                let scale = Scale { across: 40, down: 40, per: font.units.into(), shift: 0, fit: 0 };
                let glyph = font.glyph('W').unwrap();
                let area = Fit::none(scale).pixels(font.bounds(glyph).unwrap());
                let mut cells = vec![0; crate::font::cells(3 * (area.2 + 2), area.3)];
                painter.outline_glyph((0, &font), glyph, scale, area, (10 * 256, 45), (0, 60), &mut cells, (0xffff_ffff, 255));
            }
            pixels
        };
        for pattern in [false, true] {
            let sums = |pixels: &[u32]| [16, 8, 0].map(|shift| pixels.iter().map(|p| p >> shift & 0xff).sum::<u32>());
            let (grey, rgb, bgr) = (drawn(Edges::Grey, pattern), drawn(Edges::Rgb, pattern), drawn(Edges::Bgr, pattern));
            // Green tells the pixel itself, and no colour is stronger.
            let [r, g, b] = sums(&rgb);
            let all = sums(&grey)[1];
            assert!(all > 20_000 && [r, g, b].iter().all(|&sum| sum.abs_diff(all) * 50 < all), "{r} {g} {b} of {all}");
            assert!(rgb != grey && rgb.iter().zip(&bgr).all(|(a, b)| a.swap_bytes() >> 8 == b & 0xff_ffff));
        }
    }

    const CROSS: [u16; 9] = [0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0, 0b11111, 0, 0b00100];

    fn glyphs() -> Glyphs<'static> {
        Glyphs::new(vec![None; SLOTS].leak(), vec![0; SAMPLES].leak(), vec![0; POOL].leak())
    }

    fn map(w: u64, h: u64, percent: u16) -> Map {
        Map::new(Viewport::scaled(w, h, percent).unwrap(), 0, 0)
    }

    fn whole(map: Map) -> Area {
        map.view.physical()
    }

    fn pattern(rows: &[u16]) -> Pattern<'_> {
        Pattern { rows, cols: 5, pitch: (6, 10) }
    }

    /// A desktop of sorts, painted in tiles of `size`.
    fn scene(map: Map, size: (u32, u32), glyphs: &mut Glyphs<'_>) -> Vec<u32> {
        let area = whole(map);
        let mut out = vec![0u32; (area.width * area.height) as usize];
        let picture: Vec<u32> = (0..50 * 30).map(|n| 0xff00_0000 | n * 0x0305_0b).collect();
        for y in (0..area.height).step_by(size.1 as usize) {
            for x in (0..area.width).step_by(size.0 as usize) {
                let tile = Area { x: area.x + x, y: area.y + y, width: size.0.min(area.width - x), height: size.1.min(area.height - y) };
                let mut pixels = vec![0u32; (tile.width * tile.height) as usize];
                let mut p = Painter::new(&mut pixels, map, tile, glyphs).unwrap();
                p.clear(0xff10_2030);
                p.enter(-20, 13, 400, 200);
                p.fill(0, 0, 400, 200, 0xff40_4040);
                p.fill(3, 5, 7, 11, 0xffff_0000);
                for n in 0..60 {
                    p.pattern(n * 6, 20, 6, 10, pattern(&CROSS), 0xffff_ffff);
                }
                p.enter(200, 100, 50, 30);
                p.image(50, 30, 100, &picture);
                for row in 0..tile.height {
                    let from = (row * tile.width) as usize;
                    let to = ((y + row) * area.width + x) as usize;
                    out[to..to + tile.width as usize].copy_from_slice(&pixels[from..from + tile.width as usize]);
                }
            }
        }
        out
    }

    #[test]
    fn tiles_show_what_one_large_tile_does() {
        let mut glyphs = glyphs();
        for percent in [75, 100, 125, 150, 175, 200, 250, 300] {
            let map = map(1920, 1440, percent);
            let area = whole(map);
            let one = scene(map, (area.width, area.height), &mut glyphs);
            assert!(one.iter().all(|p| p >> 24 == 0xff));
            assert_eq!(scene(map, (97, 41), &mut glyphs), one, "{percent}");
        }
    }

    #[test]
    fn a_picture_of_a_window_is_all_of_it_and_no_more() {
        let texels: Vec<u32> = (0..80 * 60).map(|n| if n % 80 < 40 { 0xffff_0000 } else { 0xff00_00ff }).collect();
        for percent in [75, 100, 150, 400] {
            for small in [1, 7, 33, 50, 99] {
                let (w, h) = (80 * u32::from(small) / 100, 60 * u32::from(small) / 100);
                let (w, h) = (w.max(1), h.max(1));
                let (wide, high) = (8 * u32::from(percent), 6 * u32::from(percent));
                let mut pixels = vec![0u32; (wide * high) as usize];
                let (mut slots, mut samples, mut pool) = (vec![None; SLOTS], vec![0; SAMPLES], vec![0; POOL]);
                let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
                let map = Map::new(Viewport::scaled(wide.into(), high.into(), percent).unwrap(), 0, 0);
                let mut p = Painter::new(&mut pixels, map, Area { x: 0, y: 0, width: wide, height: high }, &mut glyphs).unwrap();
                p.enter(10, 10, w, h);
                p.shrink(small);
                p.image(80, 60, 100, &texels);
                // Its own zoom counts within it.
                p.zoom(200);
                p.fill(0, 0, 10, 30, 0xff00_ff00);
                let area = map.area(10, 10, w, h).unwrap();
                let seen = |x: u32, y: u32| pixels[(y * wide + x) as usize];
                assert_eq!(seen(area.x, area.y), 0xff00_ff00, "{percent} {small}");
                if small >= 33 {
                    assert_eq!(seen(area.x + area.width * 3 / 8, area.y + area.height / 2), 0xffff_0000, "{percent} {small}");
                    assert_eq!(seen(area.x + area.width * 3 / 4, area.y + area.height / 2), 0xff00_00ff, "{percent} {small}");
                }
                let drawn = pixels.iter().enumerate().filter(|&(_, &pixel)| pixel != 0);
                assert!(drawn.map(|(at, _)| (at as u32 % wide, at as u32 / wide)).all(|(x, y)| {
                    (area.x..area.x + area.width).contains(&x) && (area.y..area.y + area.height).contains(&y)
                }));
            }
        }
    }

    #[test]
    fn a_part_of_a_window_is_drawn_as_a_window_there() {
        let mut glyphs = glyphs();
        let mut draw = |small: Option<u16>, enter: &dyn Fn(&mut Painter<'_, '_>)| {
            let map = map(640, 480, 100);
            let mut pixels = vec![0u32; 640 * 480];
            let mut p = Painter::new(&mut pixels, map, whole(map), &mut glyphs).unwrap();
            p.enter(20, 30, 100, 80);
            if let Some(small) = small {
                p.shrink(small);
            }
            p.zoom(150);
            enter(&mut p);
            p.fill(0, 0, 10, 10, 0xffff_0000);
            p.zoom(200);
            p.pattern(6, 0, 6, 10, pattern(&CROSS), 0xffff_ffff);
            p.fill(0, 18, 200, 10, 0xff00_ff00);
            pixels
        };
        assert!(draw(None, &|p| p.enter_part(0, 60, 100, 20)) == draw(None, &|p| p.enter(20, 90, 100, 20)));
        // What is larger than the window stays in it, and so does a small picture.
        assert!(draw(None, &|p| p.enter_part(90, 70, 100, 20)) == draw(None, &|p| p.enter(110, 100, 10, 10)));
        assert!(draw(Some(50), &|p| p.enter_part(0, 60, 200, 20)) == draw(None, &|p| (p.enter(20, 60, 100, 10), p.shrink(50)).1));
    }

    #[test]
    fn a_zoomed_window_is_drawn_as_at_that_scale() {
        let mut glyphs = glyphs();
        let mut draw = |percent, zoom, tiles: (u32, u32), corner: (i32, i32)| {
            let map = Map::new(Viewport::scaled(1920, 1440, percent).unwrap(), corner.0, corner.1);
            let mut out = vec![0u32; 1920 * 1440];
            for y in (0..1440).step_by(tiles.1 as usize) {
                for x in (0..1920).step_by(tiles.0 as usize) {
                    let area = Area { x, y, width: tiles.0.min(1920 - x), height: tiles.1.min(1440 - y) };
                    let mut tile = vec![0; (area.width * area.height) as usize];
                    let mut p = Painter::new(&mut tile, map, area, &mut glyphs).unwrap();
                    p.enter(corner.0, corner.1, 640, 480);
                    p.zoom(zoom);
                    let (cols, rows) = p.cells((6, 10));
                    for row in rows {
                        for col in cols.clone() {
                            let (x, y) = (col as i32 * 6, row as i32 * 10);
                            p.fill(x, y, 6, 10, 0xff00_0000 | (col as u32 * 7) << 8 | row as u32 * 5);
                            p.pattern(x, y, 6, 10, pattern(&CROSS), 0xffff_ffff);
                            p.outline(x + 1, y + 1, 4, 8, 0xffff_0000);
                        }
                    }
                    for (row, line) in tile.chunks_exact(area.width as usize).enumerate() {
                        out[(y as usize + row) * 1920 + x as usize..][..line.len()].copy_from_slice(line);
                    }
                }
            }
            out
        };
        // The same pixels as the whole desktop at the product of the two.
        let shown = |out: &[u32], width: usize, height: usize| (0..height).flat_map(|y| out[y * 1920..][..width].to_vec()).collect::<Vec<_>>();
        for (percent, zoom, both) in [(100, 200, 200), (100, 150, 150), (150, 200, 300), (200, 150, 300)] {
            let edge = (640 * usize::from(percent) / 100, 480 * usize::from(percent) / 100);
            let zoomed = draw(percent, zoom, (1920, 1440), (0, 0));
            assert_eq!(shown(&zoomed, edge.0, edge.1), shown(&draw(both, 100, (1920, 1440), (0, 0)), edge.0, edge.1), "{percent} {zoom}");
        }
        // Tiles and the window's place leave it the same, at sizes that
        // don't come out even too.
        for (percent, zoom) in [(75, 150), (125, 150), (175, 200)] {
            let one = draw(percent, zoom, (1920, 1440), (0, 0));
            assert_eq!(draw(percent, zoom, (113, 57), (0, 0)), one, "{percent} {zoom}");
            assert_eq!(draw(percent, zoom, (1920, 1440), (-300, 77)), one, "{percent} {zoom}");
        }
    }

    #[test]
    fn a_pattern_at_its_own_size_is_its_points() {
        let mut glyphs = glyphs();
        let map = map(640, 480, 100);
        let mut pixels = vec![0u32; 60];
        let mut p = Painter::new(&mut pixels, map, Area { x: 30, y: 40, width: 6, height: 10 }, &mut glyphs).unwrap();
        p.enter(30, 40, 6, 10);
        p.pattern(0, 0, 6, 10, pattern(&CROSS), 7);
        for (row, bits) in CROSS.iter().enumerate() {
            for col in 0..6 {
                let lit = col < 5 && bits & 0x10 >> col != 0;
                assert_eq!(pixels[row * 6 + col], if lit { 7 } else { 0 });
            }
        }
    }

    #[test]
    fn larger_strokes_are_even_whole_and_smooth_only_across_corners() {
        let mut glyphs = glyphs();
        // A box: hard edges at every size, strokes as wide everywhere.
        let boxed = [0b11111u16, 0b10001, 0b10001, 0b10001, 0b11111];
        for (w, h, thick) in [(7, 12, 1), (9, 15, 2), (12, 20, 2), (15, 25, 2), (18, 30, 3), (24, 40, 4), (48, 80, 8)] {
            let mask = glyphs.mask(pattern(&boxed), w, h).unwrap().to_vec();
            let row: Vec<u8> = mask[(w * (h / 5)) as usize..][..w as usize].to_vec();
            assert_eq!(row.iter().filter(|&&c| c == 255).count(), 2 * thick, "{w}x{h} {row:?}");
            assert!(row.iter().all(|&c| c == 0 || c == 255), "{w}x{h}");
        }
        let cross = glyphs.mask(pattern(&CROSS), 24, 40).unwrap();
        assert!(cross.iter().any(|&c| c > 0 && c < 255));
        // Its two arms meet in a covered pixel.
        assert_eq!(cross[8 * 24 + 8 + 1 + 24], 255);
        // Impossible ones are refused.
        assert!(glyphs.mask(pattern(&CROSS), 0, 9).is_none());
        assert!(glyphs.mask(pattern(&CROSS), 1000, 1000).is_none());
        assert!(glyphs.mask(Pattern { rows: &[1; 13], cols: 12, pitch: (12, 13) }, 24, 26).is_none());
    }

    #[test]
    fn the_kept_patterns_are_reused_and_make_room() {
        let mut glyphs = glyphs();
        let first = glyphs.mask(pattern(&CROSS), 24, 40).unwrap().to_vec();
        let used = glyphs.used;
        glyphs.mask(pattern(&CROSS), 24, 40).unwrap();
        assert_eq!(glyphs.used, used);
        for n in 0..3000u16 {
            glyphs.mask(pattern(&[n & 31, n >> 5 & 31, n >> 10]), 24, 40).unwrap();
            assert!(glyphs.count < SLOTS && glyphs.used <= POOL);
        }
        assert_eq!(glyphs.mask(pattern(&CROSS), 24, 40).unwrap(), first);
    }

    #[test]
    fn a_line_is_seen_at_every_scale() {
        let mut glyphs = glyphs();
        for percent in [75, 100, 200, 400] {
            let map = map(2560, 1920, percent);
            let area = Area { x: 0, y: 0, width: 640, height: 200 };
            for at in 0..9 {
                let mut pixels = vec![0u32; 640 * 200];
                let mut p = Painter::new(&mut pixels, map, area, &mut glyphs).unwrap();
                p.enter(0, 0, 100, 50);
                p.fill(0, at, 100, 1, 7);
                // One at the window's far edge, wherever that falls.
                p.enter(0, 12, 100, 21 + at as u32);
                p.fill(0, 20 + at, 100, 1, 8);
                p.fill(99, 0, 1, 20, 8);
                p.enter(0, 0, 100, 50);
                p.fill(0, 10, 100, 0, 9);
                let rows = pixels.iter().step_by(640).filter(|&&p| p == 7).count();
                assert!(rows >= 1 && rows <= (usize::from(percent) / 100 + 1), "{percent}% {at}: {rows}");
                assert!(!pixels.contains(&9), "nothing has no pixel");
                assert!(pixels.iter().step_by(640).any(|&p| p == 8), "{percent}% {at}: no bottom line");
                let row = map.y(12) as usize * 640;
                assert_eq!(pixels[row..row + 640].iter().filter(|&&p| p == 8).count(), (usize::from(percent) / 100).max(1), "{percent}% {at}");
            }
        }
    }

    #[test]
    fn shapes_side_by_side_leave_no_gap_and_share_no_pixel() {
        for percent in [100, 125, 150, 175, 250] {
            let map = map(3840, 2160, percent);
            for x in -9..60 {
                let (a, b) = (map.area(x, 0, 3, 1), map.area(x + 3, 0, 5, 1));
                if let (Some(a), Some(b)) = (a, b) {
                    assert_eq!(a.x + a.width, b.x);
                }
            }
            assert_eq!(map.area(-5, -5, 5, 5), None);
            assert_eq!(map.area(5000, 0, 5, 5), None);
        }
    }

    #[test]
    fn an_image_between_sizes_is_averaged_and_keeps_its_brightness() {
        let mut glyphs = glyphs();
        let map = map(960, 720, 150);
        let texels: Vec<u32> = (0..64).map(|n| if (n % 8 + n / 8) % 2 == 0 { 0xffff_ffff } else { 0xff00_0000 }).collect();
        let mut pixels = vec![0u32; 144];
        let mut p = Painter::new(&mut pixels, map, Area { x: 0, y: 0, width: 12, height: 12 }, &mut glyphs).unwrap();
        p.enter(0, 0, 8, 8);
        p.image(8, 8, 100, &texels);
        let mean = pixels.iter().map(|p| p & 0xff).sum::<u32>() / 144;
        assert!((124..=131).contains(&mean), "{mean}");
        // The corner lies in one texel; the pixel beside it in two.
        assert_eq!((pixels[0], pixels[1]), (0xffff_ffff, 0xff80_8080));
    }

    #[test]
    fn a_painter_refuses_a_tile_it_has_no_pixels_for() {
        let mut glyphs = glyphs();
        let map = map(640, 480, 100);
        for area in [Area { x: 0, y: 0, width: 4, height: 4 }, Area { x: 0, y: 0, width: 0, height: 3 },
            Area { x: u32::MAX, y: 0, width: 3, height: 1 }, Area { x: 0, y: 0, width: u32::MAX, height: u32::MAX }] {
            assert!(Painter::new(&mut [0; 15], map, area, &mut glyphs).is_none());
        }
    }

    #[test]
    fn cells_are_those_the_tile_shows() {
        let mut glyphs = glyphs();
        let map = map(960, 720, 150);
        let mut pixels = vec![0u32; 100 * 60];
        let mut p = Painter::new(&mut pixels, map, Area { x: 90, y: 60, width: 100, height: 60 }, &mut glyphs).unwrap();
        // Logical 60..126 across and 40..80 down.
        p.enter(50, 30, 600, 400);
        assert_eq!(p.cells((6, 10)), (1..13, 1..5));
        p.enter(500, 30, 60, 40);
        assert_eq!(p.cells((6, 10)), (0..0, 0..0));
        assert_eq!(p.covers(0, 0, 640, 480), Covers::All);
        assert_eq!(p.covers(100, 0, 640, 480), Covers::Some);
        assert_eq!(p.covers(500, 0, 60, 40), Covers::Nothing);
    }
}
