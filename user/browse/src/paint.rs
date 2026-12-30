//! Painting the part of a page that is seen, strip by strip, with the
//! window's own pixels.
use alloc::{collections::BTreeMap, string::String, vec, vec::Vec};
use core::ops::Range;

use wolfos::{pixel, Gfx, Image, Window};
use wolfos_page::choose::Chosen;
use wolfos_page::form::{self, Filled, Kind, Press};
use wolfos_page::html::{Document, Id};
use wolfos_page::layout::{Layout, Letters, Piece, Show};
use wolfos_page::style::{Font, Style};

use crate::font;
use crate::picture::Picture;

const TILE: u32 = 256;
/// Pictures are kept as they are shown until they take this many pixels.
const KEPT: usize = 1 << 20;

/// Letters as they are drawn: `scale` pixels to a hundred of the page's.
pub struct Measure {
    pub scale: i32,
}

fn look(font: Font, scale: i32) -> font::Look {
    let em = (i32::from(font.size) * scale + 50) / 100;
    font::Look { em: em.clamp(1, 2000) as u16, bold: font.bold, slanted: font.italic, fixed: font.mono }
}

impl Measure {
    fn back(&self, pixels: i32) -> i32 {
        (pixels.max(0) as u64 * 100).div_ceil(self.scale as u64) as i32
    }
}

impl Letters for Measure {
    fn width(&mut self, font: Font, text: &str) -> i32 {
        let look = look(font, self.scale);
        self.back(text.chars().map(|c| font::advance(look, c)).fold(0, i32::saturating_add).min(1 << 24))
    }
    fn height(&mut self, font: Font) -> (i32, i32) {
        let (up, down) = font::height(look(font, self.scale));
        (self.back(up), self.back(down))
    }
}

/// Where the page is seen, in the window's units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub top: u32,
    pub width: u32,
    pub height: u32,
    pub percent: u16,
}

/// A strip as wide as the page: images of WolfGPU's side by side, used again
/// for each strip and each time it is drawn.
pub struct Strip {
    pub place: Place,
    images: Vec<(Image, u32, u32)>,
    width: i32,
    rows: u32,
    pixels: Vec<u32>,
}

impl Strip {
    pub fn new(place: Place) -> Option<Self> {
        let step = (TILE * 100 / u32::from(place.percent.max(100))).max(1);
        let first = |unit: u32| pixel(unit, place.percent);
        let width = first(place.width);
        // Lower ones where other programs hold most of WolfGPU's memory.
        for rows in [TILE / 2, TILE / 4, TILE / 16] {
            let mut images = Vec::new();
            for from in (0..place.width).step_by(step as usize) {
                let to = (from + step).min(place.width);
                match Image::new(first(to) - first(from), rows) {
                    Ok(image) => images.push((image, from, to)),
                    Err(_) => break,
                }
            }
            if images.last().is_some_and(|last| last.2 == place.width) {
                return Some(Self { place, images, width: width as i32, rows, pixels: vec![0; (width * rows) as usize] });
            }
        }
        None
    }
}

/// What the person does with the page, as far as it is seen.
pub struct Hand<'a> {
    /// The part the keyboard is on, where in its text, and what is chosen of it.
    pub on: Option<Id>,
    pub at: usize,
    pub part: Range<usize>,
    /// The words that are chosen.
    pub chosen: Option<Chosen>,
    /// The piece that was found.
    pub found: Option<usize>,
    pub filled: &'a Filled,
    pub accent: u32,
    pub on_accent: u32,
}

/// Pictures as they are shown.
#[derive(Default)]
pub struct Shrunk {
    all: BTreeMap<String, (i32, i32, Vec<u32>)>,
    pixels: usize,
}

impl Shrunk {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// `bytes` as `w` by `h` pixels.
    fn get(&mut self, name: &str, bytes: &[u8], w: i32, h: i32) -> Option<&[u32]> {
        if self.all.get(name).is_none_or(|(tw, th, _)| (*tw, *th) != (w, h)) {
            if self.pixels > KEPT {
                self.clear();
            }
            let made = shrink(bytes, w, h).unwrap_or_default();
            self.pixels += made.len();
            self.all.insert(name.into(), (w, h, made));
        }
        self.all.get(name).map(|(_, _, pixels)| &**pixels).filter(|pixels| !pixels.is_empty())
    }
}

/// Each new pixel is the middle of those it covers, by how opaque they are.
fn shrink(bytes: &[u8], w: i32, h: i32) -> Option<Vec<u32>> {
    let picture = Picture::parse(bytes).ok()?;
    let (own_w, own_h) = picture.size();
    let (wide, high) = (u64::from(own_w), u64::from(own_h));
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || w * h > 16 << 20 {
        return None;
    }
    let mut out: Vec<u32> = Vec::new();
    out.try_reserve_exact(w * h).ok()?;
    out.resize(w * h, 0);
    let from = |at: usize, all: u64, parts: usize| (at as u64 * all / parts as u64) as usize;
    let mut sums = vec![[0u64; 5]; w];
    let mut row = 0;
    picture.rows(|y, line| {
        let y = u64::from(y);
        // The rows of the new picture this one is in: many if it grows.
        while row < h {
            let (first, last) = (from(row, high, h) as u64, (from(row + 1, high, h) as u64).max(from(row, high, h) as u64 + 1));
            if y < first {
                break;
            }
            for (x, sum) in sums.iter_mut().enumerate() {
                let left = from(x, wide, w);
                let right = from(x + 1, wide, w).max(left + 1);
                for pixel in &line[left..right.min(line.len())] {
                    let alpha = u64::from(pixel >> 24);
                    for (n, part) in sum[..3].iter_mut().enumerate() {
                        *part += alpha * u64::from(pixel >> (8 * n) & 0xff);
                    }
                    sum[3] += alpha;
                    sum[4] += 1;
                }
            }
            if y + 1 < last {
                break;
            }
            for (out, sum) in out[row * w..].iter_mut().zip(&mut sums) {
                let [blue, green, red, alpha, count] = core::mem::take(sum);
                let part = |sum: u64| (sum / alpha.max(1)) as u32;
                *out = ((alpha / count.max(1)) as u32) << 24 | part(red) << 16 | part(green) << 8 | part(blue);
            }
            row += 1;
        }
        row < h
    }).ok()?;
    Some(out)
}

fn mix(over: u32, under: u32, by: u32) -> u32 {
    let part = |shift: u32| ((over >> shift & 0xff) * by + (under >> shift & 0xff) * (255 - by) + 127) / 255 << shift;
    0xff00_0000 | part(16) | part(8) | part(0)
}

/// Some rows of the page's pixels.
struct Rows<'a> {
    pixels: &'a mut [u32],
    width: i32,
    top: i32,
    bottom: i32,
}

/// Left, top, right, bottom.
type Box4 = (i32, i32, i32, i32);

impl Rows<'_> {
    fn fill(&mut self, (x0, y0, x1, y1): Box4, colour: u32) {
        let (x0, x1) = (x0.clamp(0, self.width) as usize, x1.clamp(0, self.width) as usize);
        let alpha = colour >> 24;
        if x0 >= x1 || alpha == 0 {
            return;
        }
        for y in y0.max(self.top)..y1.min(self.bottom) {
            let row = ((y - self.top) * self.width) as usize;
            let row = &mut self.pixels[row + x0..row + x1];
            if alpha == 255 {
                row.fill(colour);
            } else {
                row.iter_mut().for_each(|pixel| *pixel = mix(colour, *pixel, alpha));
            }
        }
    }

    fn frame(&mut self, (x0, y0, x1, y1): Box4, thick: i32, colour: u32) {
        self.fill((x0, y0, x1, y0 + thick), colour);
        self.fill((x0, y1 - thick, x1, y1), colour);
        self.fill((x0, y0 + thick, x0 + thick, y1 - thick), colour);
        self.fill((x1 - thick, y0 + thick, x1, y1 - thick), colour);
    }

    /// Letters that stand on `base`, only between `left` and `right`.
    fn text(&mut self, text: &str, look: font::Look, (mut x, base): (i32, i32), (left, right): (i32, i32), colour: u32) {
        let (up, down) = font::height(look);
        // Some reach a little further than a line.
        if base - 2 * up > self.bottom || base + 2 * down + up < self.top {
            return;
        }
        let (left, right) = (left.max(0), right.min(self.width));
        for c in text.chars() {
            let wide = font::advance(look, c);
            if x >= right {
                return;
            }
            if x + 2 * wide + up > left && c > ' ' {
                let letter = font::letter(look, c);
                let to = (x + letter.left, base + letter.top);
                if letter.width > 0 {
                    for (y, row) in (to.1..).zip(letter.mask.chunks_exact(letter.width as usize)) {
                        if !(self.top..self.bottom).contains(&y) {
                            continue;
                        }
                        let line = ((y - self.top) * self.width) as usize;
                        for (x, &cover) in (to.0..).zip(row) {
                            if cover != 0 && (left..right).contains(&x) {
                                let pixel = &mut self.pixels[line + x as usize];
                                *pixel = mix(colour, *pixel, cover.into());
                            }
                        }
                    }
                }
            }
            x += wide;
        }
    }

    /// The chosen `part` of letters that were drawn like this, over them.
    fn chosen(&mut self, text: &str, part: Range<usize>, look: font::Look, (x, base): (i32, i32), (left, right): (i32, i32), hand: &Hand<'_>) {
        if part.is_empty() {
            return;
        }
        let wide = |to: usize| text.get(..to).unwrap_or(text).chars().map(|c| font::advance(look, c)).fold(0, i32::saturating_add);
        let (up, down) = font::height(look);
        let (from, to) = ((x + wide(part.start)).max(left), (x + wide(part.end)).min(right));
        self.fill((from, base - up, to, base + down), hand.accent);
        self.text(text, look, (x, base), (from, to), hand.on_accent);
    }

    fn picture(&mut self, (x0, y0): (i32, i32), w: i32, pixels: &[u32]) {
        for (y, row) in (y0..).zip(pixels.chunks_exact(w as usize)) {
            if !(self.top..self.bottom).contains(&y) {
                continue;
            }
            let line = ((y - self.top) * self.width) as usize;
            for (x, &pixel) in (x0..).zip(row) {
                if (0..self.width).contains(&x) {
                    let under = &mut self.pixels[line + x as usize];
                    *under = mix(pixel, *under, pixel >> 24);
                }
            }
        }
    }
}

/// A page that is painted.
pub struct Painted<'a> {
    pub document: &'a Document,
    pub styles: &'a [Style],
    pub layout: &'a Layout,
    /// The bytes and the name of a picture.
    pub picture: &'a dyn Fn(Id) -> Option<(&'a str, &'a [u8])>,
}

impl Painted<'_> {
    /// Draw what is seen from (`left`, `top`) of the page, which has `scale`
    /// pixels to a hundred of its own.
    pub fn draw(&self, window: &Window, list: &mut Gfx, strip: &mut Strip, shrunk: &mut Shrunk, hand: &Hand<'_>, (left, top): (i32, i32), scale: i32) -> Result<(), u64> {
        let place = strip.place;
        let first = |unit: u32| pixel(unit, place.percent);
        let start = first(place.top);
        let step = (strip.rows * 100 / u32::from(place.percent.max(100))).clamp(1, TILE);
        let mut part = Vec::new();
        for from in (place.top..place.top + place.height).step_by(step as usize) {
            let to = (from + step).min(place.top + place.height);
            let (y0, y1) = ((first(from) - start) as i32, (first(to) - start) as i32);
            let used = ((y1 - y0) * strip.width) as usize;
            let mut rows = Rows { pixels: &mut strip.pixels[..used], width: strip.width, top: y0, bottom: y1 };
            rows.pixels.fill(self.layout.ground | 0xff00_0000);
            self.rows(&mut rows, shrunk, hand, (left, top), scale);
            list.reset();
            for (image, a, b) in &strip.images {
                let (at, w) = (first(*a) as usize, (first(*b) - first(*a)) as usize);
                part.clear();
                for row in strip.pixels[..used].chunks_exact(strip.width as usize) {
                    part.extend_from_slice(&row[at..at + w]);
                }
                image.fill(&part)?;
                list.stretch(image, (0, 0, w as u16, (y1 - y0) as u16), (*a as i16, from as i16), ((b - a) as u16, (to - from) as u16));
            }
            window.draw(list)?;
        }
        Ok(())
    }

    fn rows(&self, rows: &mut Rows<'_>, shrunk: &mut Shrunk, hand: &Hand<'_>, (left, top): (i32, i32), scale: i32) {
        let to = |v: i32| (i64::from(v) * i64::from(scale)).div_euclid(100).clamp(-(1 << 28), 1 << 28) as i32;
        let (left, top) = (to(left), to(top));
        let thin = to(1).max(1);
        let mut focus: Vec<Box4> = Vec::new();
        for (n, piece) in self.layout.pieces.iter().enumerate() {
            let at = (to(piece.x) - left, to(piece.y) - top, to(piece.x + piece.w) - left, to(piece.y + piece.h) - top);
            if at.3 + 40 < rows.top || at.1 - 40 > rows.bottom {
                continue;
            }
            if hand.on.is_some() && (piece.link == hand.on || (Some(piece.node) == hand.on && matches!(piece.show, Show::Control(_)))) && !matches!(piece.show, Show::Fill(_)) {
                focus.push(at);
            }
            match piece.show {
                Show::Fill(colour) => rows.fill((at.0, at.1, at.2.max(at.0 + 1), at.3.max(at.1 + 1)), colour),
                Show::Text { font, colour, under, struck, .. } => {
                    let look = look(font, scale);
                    let up = font::height(look).0;
                    let colour = if hand.found == Some(n) {
                        rows.fill(at, 0xffff_d84a);
                        0xff10_1010
                    } else {
                        colour
                    };
                    let text = self.layout.text(piece);
                    rows.text(text, look, (at.0, at.1 + up), (i32::MIN, i32::MAX), colour);
                    let part = hand.chosen.map_or(0..0, |chosen| chosen.part(self.layout, n));
                    rows.chosen(text, part, look, (at.0, at.1 + up), (i32::MIN, i32::MAX), hand);
                    if under {
                        rows.fill((at.0, at.1 + up + thin, at.2, at.1 + up + 2 * thin), colour);
                    }
                    if struck {
                        rows.fill((at.0, at.1 + up * 2 / 3, at.2, at.1 + up * 2 / 3 + thin), colour);
                    }
                }
                Show::Picture => {
                    let (w, h) = (at.2 - at.0, at.3 - at.1);
                    match (self.picture)(piece.node).and_then(|(name, bytes)| shrunk.get(name, bytes, w, h)) {
                        Some(pixels) => rows.picture((at.0, at.1), w, pixels),
                        None => rows.frame(at, thin, mix(self.styles[piece.node as usize].colour, self.layout.ground, 90)),
                    }
                }
                Show::Control(font) => self.control(rows, piece, at, look(font, scale), thin, hand),
            }
        }
        for (x0, y0, x1, y1) in focus {
            rows.frame((x0 - 2 * thin, y0 - 2 * thin, x1 + 2 * thin, y1 + 2 * thin), 2 * thin, hand.accent);
        }
    }

    fn control(&self, rows: &mut Rows<'_>, piece: &Piece, at: Box4, look: font::Look, thin: i32, hand: &Hand<'_>) {
        let (id, style) = (piece.node, &self.styles[piece.node as usize]);
        let kind = Kind::of(self.document, id);
        let ink = style.colour;
        let edge = mix(ink, style.on, 130);
        let ground = style.ground.unwrap_or(if matches!(kind, Kind::Button(_)) { mix(ink, style.on, 32) } else { style.on });
        let (x0, y0, x1, y1) = at;
        let (up, down) = font::height(look);
        let wide = |text: &str| text.chars().map(|c| font::advance(look, c)).sum::<i32>();
        let base = y0 + (y1 - y0 - up - down) / 2 + up;
        rows.fill(at, ground);
        rows.frame(at, thin, edge);
        let inner = (x0 + 5 * thin, x1 - 5 * thin);
        match kind {
            Kind::Button(_) | Kind::Other => {
                let label = if kind == Kind::Other { String::from("—") } else { button(self.document, id) };
                rows.text(&label, look, ((x0 + x1 - wide(&label)) / 2, base), (x0, x1), ink);
            }
            Kind::Check | Kind::Choice => {
                if hand.filled.on(self.document, id) {
                    let in_by = ((x1 - x0) / 4).max(1);
                    rows.fill((x0 + in_by, y0 + in_by, x1 - in_by, y1 - in_by), ink);
                }
            }
            Kind::List => {
                let options = form::options(self.document, id);
                let label = options.get(hand.filled.one(self.document, id)).map_or("", |(_, label, _)| label);
                let arrow = wide("▾") + 4 * thin;
                rows.text(label, look, (inner.0, base), (inner.0, inner.1 - arrow), ink);
                rows.text("▾", look, (inner.1 - arrow + 4 * thin, base), (x0, x1), ink);
            }
            Kind::Line { secret } => {
                let text = hand.filled.words(self.document, id);
                let writes = hand.on == Some(id);
                let dots = |text: &str| -> String { if secret { text.chars().map(|_| '•').collect() } else { text.into() } };
                if text.is_empty() && !writes {
                    let told = self.document.attribute(id, "placeholder").unwrap_or("");
                    rows.text(told, look, (inner.0, base), inner, edge);
                    return;
                }
                let before = wide(&dots(text.get(..hand.at.min(text.len())).unwrap_or("")));
                // The place that is written at is always seen.
                let shift = if writes { (before - (inner.1 - inner.0) + 2 * thin).max(0) } else { 0 };
                rows.text(&dots(&text), look, (inner.0 - shift, base), inner, ink);
                if writes {
                    let to = |at: usize| dots(text.get(..at).unwrap_or(&text)).len();
                    rows.chosen(&dots(&text), to(hand.part.start)..to(hand.part.end), look, (inner.0 - shift, base), inner, hand);
                    let x = inner.0 - shift + before;
                    rows.fill((x, base - up, x + thin, base + down), ink);
                }
            }
            Kind::Words => {
                let text = hand.filled.words(self.document, id);
                let writes = hand.on == Some(id);
                let line = up + down;
                let seen = ((y1 - y0 - 6 * thin) / line).max(1) as usize;
                let on = text.get(..hand.at.min(text.len())).unwrap_or("").matches('\n').count();
                let first = if writes { (on + 1).saturating_sub(seen) } else { 0 };
                let mut from = 0;
                for (n, words) in text.split('\n').enumerate() {
                    if n >= first && n < first + seen {
                        let base = y0 + 3 * thin + (n - first) as i32 * line + up;
                        rows.text(words, look, (inner.0, base), inner, ink);
                        if writes {
                            let to = |at: usize| at.saturating_sub(from).min(words.len());
                            rows.chosen(words, to(hand.part.start)..to(hand.part.end), look, (inner.0, base), inner, hand);
                        }
                        if writes && n == on {
                            let x = inner.0 + wide(words.get(..hand.at.saturating_sub(from)).unwrap_or(words));
                            rows.fill((x.min(inner.1), base - up, x.min(inner.1) + thin, base + down), ink);
                        }
                    }
                    from += words.len() + 1;
                }
            }
        }
    }
}

/// What is on a button, in the desktop's language if the page says nothing.
pub fn button(document: &Document, id: Id) -> String {
    let label = form::label(document, id);
    match (Kind::of(document, id), &*label) {
        (Kind::Button(Press::Nothing), "…") => String::from("—"),
        _ => label,
    }
}
