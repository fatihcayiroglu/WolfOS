//! Fitting outlines to the pixel grid (ADR-0450): strokes that would lie
//! between pixels and come out grey are moved and widened to whole ones.
//!
//! The strokes are found in the outline itself, so fonts need no
//! instructions and none of theirs are run: straight or flat stretches of
//! a contour are edges, an edge with ink above it and the next one with ink
//! below it make a stroke. Between strokes an outline is stretched evenly.
//! A glyph whose strokes find no room keeps its shape.

use crate::font::{FINE, Font, Pen, Scale};

/// Edges a glyph has at most in each direction; more are not looked at.
const EDGES: usize = 40;
/// Strokes likewise.
const STROKES: usize = 12;
/// Places of a glyph that are given a pixel.
const PLACES: usize = 32;
/// Pixels per em from which on nothing needs fitting.
const LARGE: u32 = 72;

#[derive(Clone, Copy)]
struct Edge {
    at: i32,
    /// Ink lies on the side of the greater numbers.
    begins: bool,
    long: i32,
    /// Where it lies in the other direction.
    span: (i32, i32),
}

/// The edges of a glyph along one direction.
struct Edges {
    list: [Edge; EDGES],
    count: usize,
    near: i32,
}

impl Edges {
    fn add(&mut self, at: i32, begins: bool, span: (i32, i32)) {
        let long = span.1 - span.0;
        if let Some(edge) = self.list[..self.count].iter_mut().find(|edge| edge.begins == begins && (edge.at - at).abs() <= self.near) {
            edge.long += long;
            edge.span = (edge.span.0.min(span.0), edge.span.1.max(span.1));
        } else if self.count < EDGES {
            self.list[self.count] = Edge { at, begins, long, span };
            self.count += 1;
        }
    }
}

/// Finds the edges of a glyph.
struct Finder {
    /// Those across, by height, and those upright, by distance.
    flat: Edges,
    upright: Edges,
    units: i32,
    at: (i32, i32),
    start: (i32, i32),
    /// Twice the area, more than nothing if ink lies left of a contour.
    area: i64,
}

impl Finder {
    fn stretch(&mut self, to: (i32, i32)) {
        let from = self.at;
        self.at = to;
        self.area += i64::from(from.0) * i64::from(to.1) - i64::from(to.0) * i64::from(from.1);
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let least = self.units / 40;
        // Ink is on the right: below what runs to the right, and right of
        // what runs up.
        if dx.abs() >= least && dy.abs() * 12 <= dx.abs() {
            self.flat.add((from.1 + to.1) / 2, dx < 0, (from.0.min(to.0), from.0.max(to.0)));
        } else if dy.abs() >= least && dx.abs() * 12 <= dy.abs() {
            self.upright.add((from.0 + to.0) / 2, dy > 0, (from.1.min(to.1), from.1.max(to.1)));
        }
    }
}

impl Pen for Finder {
    fn begin(&mut self, to: (i32, i32)) {
        self.stretch_closed();
        (self.at, self.start) = (to, to);
    }

    fn line(&mut self, to: (i32, i32)) {
        self.stretch(to);
    }

    fn curve(&mut self, by: (i32, i32), to: (i32, i32)) {
        self.stretch(by);
        self.stretch(to);
    }
}

impl Finder {
    fn stretch_closed(&mut self) {
        if self.at != self.start {
            self.stretch(self.start);
        }
    }
}

/// Where a direction's strokes go: distances in the font's units, and in
/// 256ths of a pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Axis {
    from: [i32; PLACES],
    to: [i32; PLACES],
    count: usize,
}

impl Axis {
    fn place(&self, v: i32, scale: impl Fn(i32) -> i32) -> i32 {
        let (from, to) = (&self.from[..self.count], &self.to[..self.count]);
        let Some(last) = self.count.checked_sub(1) else { return scale(v) };
        match from.iter().position(|&edge| v <= edge) {
            Some(0) => to[0] - (scale(from[0]) - scale(v)),
            Some(n) => {
                let (a, b) = (from[n - 1], from[n]);
                to[n - 1] + (i64::from(v - a) * i64::from(to[n] - to[n - 1]) / i64::from((b - a).max(1))) as i32
            }
            None => to[last] + scale(v) - scale(from[last]),
        }
    }

    /// Put `from` at `to`, if that is between what is on its sides, and by
    /// at least `room`.
    fn pin(&mut self, from: i32, to: i32, room: i32) {
        let at = self.from[..self.count].iter().position(|&edge| edge >= from).unwrap_or(self.count);
        if self.count == PLACES || self.count > at && (self.from[at] == from || self.to[at] < to + room)
            || at > 0 && self.to[at - 1] + room > to
        {
            return;
        }
        self.from.copy_within(at..self.count, at + 1);
        self.to.copy_within(at..self.count, at + 1);
        (self.from[at], self.to[at]) = (from, to);
        self.count += 1;
    }

    /// Place the strokes among `edges`; none if they find no room.
    /// `usual` is how wide strokes should be. `ends` are where the glyphs beside it join, which must not move.
    /// `zero` is whether one that begins at nothing, a letter that stands on
    /// the line, begins on a whole pixel, and others end on one.
    fn fit(edges: &mut Edges, units: i32, zero: bool, ends: Option<(i32, i32)>, usual: i32, scale: impl Fn(i32) -> i32) -> Self {
        let edges = &mut edges.list[..edges.count];
        edges.sort_unstable_by_key(|edge| edge.at);
        // Thinner where strokes as wide as they should be are too many.
        (0..3).find_map(|less| Self::placed(edges, units, zero, ends, (usual, less), &scale)).unwrap_or_default()
    }

    /// The same with strokes `less` pixels thinner than they should be, if
    /// they find room.
    fn placed(edges: &[Edge], units: i32, zero: bool, ends: Option<(i32, i32)>, (usual, less): (i32, i32), scale: &impl Fn(i32) -> i32) -> Option<Self> {
        let ends = ends.filter(|ends| ends.0 < ends.1);
        let inside = |stroke: &Edge| ends.is_some_and(|ends| stroke.at >= ends.0 && stroke.at < ends.1);
        let least = units / 16;
        // Begin, end, where it goes, how wide.
        let mut strokes = [(0, 0, 0, 0); STROKES];
        let mut count = 0;
        let mut past = i32::MIN;
        for (n, edge) in edges.iter().enumerate() {
            if !edge.begins || edge.long < least || edge.at <= past || count == STROKES {
                continue;
            }
            let meets = |end: &&Edge| {
                !end.begins && end.long >= least && end.at > edge.at && end.span.0 < edge.span.1 && end.span.1 > edge.span.0
            };
            let Some(end) = edges[n + 1..].iter().find(meets) else { continue };
            if end.at - edge.at > units / 5 {
                continue;
            }
            let (low, high) = (scale(edge.at), scale(end.at));
            // Those of about a letter's usual weight all get the same, a
            // little more than drawn: thin strokes look paler than they are.
            let drawn = end.at - edge.at;
            let wide = if (units / 26..=units / 9).contains(&drawn) { usual } else { high - low };
            let wide = ((wide + FINE * 4 / 5) / FINE - less).max(1) * FINE;
            let whole = |v: i32| (v + FINE / 2).div_euclid(FINE) * FINE;
            let to = if !zero {
                whole((low + high - wide) / 2)
            } else if edge.at.abs() <= units / 24 {
                0
            } else {
                whole(high) - wide
            };
            // Between the ends, if it is between them.
            let to = match ends {
                Some(ends) if inside(edge) => to.min(scale(ends.1).div_euclid(FINE) * FINE - wide).max((scale(ends.0) + FINE - 1).div_euclid(FINE) * FINE),
                _ => to,
            };
            strokes[count] = (edge.at, end.at, to, wide);
            count += 1;
            past = end.at;
        }
        let strokes = &mut strokes[..count];
        // Room between two: at least a pixel, unless there hardly was any.
        let gap = |a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)| if scale(b.0) - scale(a.1) > FINE / 4 { FINE } else { 0 };
        for n in 1..count {
            let before = strokes[n - 1];
            strokes[n].2 = strokes[n].2.max(before.2 + before.3 + gap(before, strokes[n]));
        }
        if let Some(last) = strokes.last_mut() {
            // Not out over the top; then back down.
            let top = (scale(last.1) + FINE * 3 / 4).div_euclid(FINE) * FINE;
            last.2 = last.2.min(top - last.3);
            let first = strokes[0].2;
            for n in (1..count).rev() {
                let after = strokes[n];
                strokes[n - 1].2 = strokes[n - 1].2.min(after.2 - gap(strokes[n - 1], after) - strokes[n - 1].3);
            }
            if first - strokes[0].2 > FINE / 2 && count > 1 {
                return None;
            }
        }
        let mut out = Self::default();
        for &(low, high, to, wide) in strokes.iter() {
            (out.from[out.count], out.to[out.count]) = (low, to);
            (out.from[out.count + 1], out.to[out.count + 1]) = (high, to + wide);
            out.count += 2;
        }
        // Edges that make no stroke, as the ends of one do, go to the
        // nearest whole pixel, and ends stay, where nothing is in the way.
        for edge in edges.iter().filter(|edge| edge.long >= least) {
            out.pin(edge.at, (scale(edge.at) + FINE / 2).div_euclid(FINE) * FINE, FINE);
        }
        for end in ends.into_iter().flat_map(|ends| [ends.0, ends.1]) {
            out.pin(end, scale(end), 0);
        }
        Some(out)
    }
}

/// How a glyph's outline goes onto pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    scale: Scale,
    across: Axis,
    down: Axis,
}

/// Which directions to fit, for [`Scale::fit`].
pub const ACROSS: u8 = 1;
pub const DOWN: u8 = 2;
/// The glyph joins those beside it: its ends stay where they are.
pub const JOINS: u8 = 4;

impl Fit {
    /// The plain scale.
    pub fn none(scale: Scale) -> Self {
        Self { scale, across: Axis::default(), down: Axis::default() }
    }

    /// As `scale.fit` asks.
    pub fn new(font: &Font<'_>, glyph: u16, scale: Scale) -> Self {
        let mut fit = Self::none(scale);
        let units = i32::from(font.units).max(1);
        let size = |by: u32| u64::from(by) * units as u64 / u64::from(scale.per.max(1));
        if scale.fit == 0 || size(scale.down).max(size(scale.across)) >= u64::from(LARGE) {
            return fit;
        }
        let none = Edge { at: 0, begins: false, long: 0, span: (0, 0) };
        let edges = || Edges { list: [none; EDGES], count: 0, near: units / 64 };
        let mut finder = Finder { flat: edges(), upright: edges(), units, at: (0, 0), start: (0, 0), area: 0 };
        if font.draw(glyph, &mut finder).is_none() {
            return fit;
        }
        finder.stretch_closed();
        if finder.area > 0 {
            for edge in finder.flat.list.iter_mut().chain(&mut finder.upright.list) {
                edge.begins = !edge.begins;
            }
        }
        // The same both ways, also where letters are made wider.
        let usual = -scale.fine((0, units / 13)).1;
        if scale.fit & DOWN != 0 {
            fit.down = Axis::fit(&mut finder.flat, units, true, None, usual, |v| -scale.fine((0, v)).1);
        }
        if scale.fit & ACROSS != 0 {
            let ends = (scale.fit & JOINS != 0).then(|| (0, i32::from(font.advance(glyph))));
            fit.across = Axis::fit(&mut finder.upright, units, false, ends, usual, |v| scale.fine((v, 0)).0);
        }
        fit
    }

    /// A point in 256ths of a pixel, y downwards.
    pub(crate) fn fine(&self, (x, y): (i32, i32)) -> (i32, i32) {
        (self.across.place(x, |v| self.scale.fine((v, 0)).0), -self.down.place(y, |v| -self.scale.fine((0, v)).1))
    }

    /// The pixels a glyph with these bounds touches: left, top, width and
    /// height, from its origin.
    pub fn pixels(&self, bounds: [i16; 4]) -> (i32, i32, u32, u32) {
        let (x0, y1) = self.fine((bounds[0].into(), bounds[1].into()));
        let (x1, y0) = self.fine((bounds[2].into(), bounds[3].into()));
        let (left, top) = (x0.div_euclid(FINE), y0.div_euclid(FINE));
        ((left), (top), ((x1 + FINE - 1).div_euclid(FINE) - left).max(1) as u32, ((y1 + FINE - 1).div_euclid(FINE) - top).max(1) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::{self, Filler, cells};
    use crate::font::tests::FONTS as FILE;

    fn font_with(ch: char) -> (Font<'static>, u16) {
        (0..font::count(FILE)).filter_map(|n| Font::new(FILE, n)).find_map(|font| font.glyph(ch).map(|glyph| (font, glyph))).unwrap()
    }

    fn mask(font: &Font<'_>, glyph: u16, scale: Scale) -> (u32, Vec<u8>) {
        let fit = Fit::new(font, glyph, scale);
        let area = fit.pixels(font.bounds(glyph).unwrap());
        let mut room = vec![0; cells(area.2, area.3)];
        let mut filler = Filler::new(&mut room, area, fit).unwrap();
        font.draw(glyph, &mut filler).unwrap();
        let mut mask = vec![0; (area.2 * area.3) as usize];
        filler.finish(&mut mask);
        (area.2, mask)
    }

    fn at(font: &Font<'_>, pixels: u32, fit: u8) -> Scale {
        Scale { across: pixels, down: pixels, per: font.units.into(), shift: 0, fit }
    }

    /// The share of the ink's edge that is grey, in percent.
    fn grey(mask: &[u8]) -> usize {
        let grey = mask.iter().filter(|&&m| (24..=231).contains(&m)).count();
        grey * 100 / mask.iter().filter(|&&m| m > 23).count().max(1)
    }

    #[test]
    fn straight_strokes_come_out_in_whole_pixels() {
        // Letters of strokes across and upright only.
        for ch in ['一', '工', '日', '口', '王', '田', '中', '三', 'ㅁ', 'ㅂ', 'H', 'E', 'П', 'Г'] {
            let (font, glyph) = font_with(ch);
            for pixels in [10, 11, 12, 13, 15, 16, 17, 20, 24, 30] {
                let (_, mask) = mask(&font, glyph, at(&font, pixels, ACROSS | DOWN));
                assert!(grey(&mask) <= 12, "{ch} {pixels}: {}% grey", grey(&mask));
            }
        }
    }

    #[test]
    fn every_glyph_is_less_grey_or_as_it_was() {
        // Over many characters fitted glyphs are clearly sharper, and none
        // gets much larger or loses its ink.
        let text = "永和九年歲在癸丑暮春之初會于稽山陰蘭亭修禊事也かなカナ한글맞춤법שדבקאבגדฟหกดԱԲԳაბგ∑√☺";
        for pixels in [10, 13, 15, 20, 30] {
            let mut sums = [0; 2];
            for ch in text.chars() {
                let (font, glyph) = font_with(ch);
                let [plain, fitted] = [0, ACROSS | DOWN].map(|fit| mask(&font, glyph, at(&font, pixels, fit)));
                let ink = |mask: &[u8]| mask.iter().map(|&m| usize::from(m)).sum::<usize>();
                assert!(ink(&fitted.1) * 10 >= ink(&plain.1) * 7, "{ch} {pixels}");
                assert!(fitted.0 <= plain.0 + 2 && fitted.1.len() as u32 / fitted.0 <= plain.1.len() as u32 / plain.0 + 2, "{ch} {pixels}");
                sums[0] += grey(&plain.1);
                sums[1] += grey(&fitted.1);
            }
            eprintln!("{pixels} pixels per em: grey {}% -> {}%", sums[0] / text.chars().count(), sums[1] / text.chars().count());
            assert!(sums[1] * 100 < sums[0] * 90, "{pixels}: {sums:?}");
        }
    }

    #[test]
    fn strokes_keep_their_order_and_number() {
        // The rows of 三 and 王 stay three, whatever the size.
        for ch in ['三', '王', '目'] {
            let (font, glyph) = font_with(ch);
            let rows = if ch == '目' { 4 } else { 3 };
            for pixels in 9..40 {
                let (width, mask) = mask(&font, glyph, at(&font, pixels, ACROSS | DOWN));
                let lit: Vec<bool> = mask.chunks(width as usize).map(|row| {
                    row.iter().filter(|&&m| m > 128).count() * 2 > width as usize
                }).collect();
                let count = lit.windows(2).filter(|pair| pair[1] && !pair[0]).count() + usize::from(lit[0]);
                assert_eq!(count, rows, "{ch} at {pixels}: {lit:?}");
            }
        }
    }

    #[test]
    fn large_glyphs_and_those_not_asked_for_keep_their_shape() {
        let (font, glyph) = font_with('永');
        let large = at(&font, LARGE, ACROSS | DOWN);
        assert_eq!(Fit::new(&font, glyph, large), Fit::none(large));
        let plain = at(&font, 12, 0);
        assert_eq!(Fit::new(&font, glyph, plain), Fit::none(plain));
        let down = Fit::new(&font, glyph, at(&font, 12, DOWN));
        assert!(down.across.count == 0 && down.down.count != 0);
    }

    #[test]
    fn places_never_run_backwards() {
        for index in 0..font::count(FILE) {
            let font = Font::new(FILE, index).unwrap();
            for glyph in (0..font.glyphs).step_by(37) {
                for (pixels, how) in [(8, 3), (13, 3), (21, 3), (8, 7), (13, 7), (21, 7)] {
                    let fit = Fit::new(&font, glyph, at(&font, pixels, how));
                    let mut last = (i32::MIN, i32::MAX);
                    for v in -400..700 {
                        let next = fit.fine((v, v));
                        assert!(next.0 >= last.0 && next.1 <= last.1, "font {index} glyph {glyph} {pixels}px at {v}");
                        last = next;
                    }
                }
            }
        }
    }
}
