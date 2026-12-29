//! TrueType fonts (ADR-0447): the tables of a font or a collection, which
//! glyph a character has, how far it advances, and its outline worked out
//! into how much of each pixel it covers.
//!
//! Every read is checked against the file's bytes: a damaged font gives a
//! missing glyph, or none, but never more than that. Numbers are whole; the
//! kernel has no floating point.

use crate::fit::Fit;

/// Big-endian numbers at a place in a table.
#[derive(Clone, Copy, Debug)]
pub struct Data<'a>(pub &'a [u8]);

impl<'a> Data<'a> {
    pub const NONE: Self = Self(&[]);

    pub fn u8(self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }

    pub fn u16(self, at: usize) -> Option<u16> {
        Some(u16::from_be_bytes(self.0.get(at..at.checked_add(2)?)?.try_into().ok()?))
    }

    pub fn i16(self, at: usize) -> Option<i16> {
        self.u16(at).map(|v| v as i16)
    }

    pub fn u32(self, at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(self.0.get(at..at.checked_add(4)?)?.try_into().ok()?))
    }

    /// The same bytes from `at` on.
    pub fn from(self, at: usize) -> Option<Self> {
        self.0.get(at..).map(Self)
    }

    /// The table a 16-bit offset at `at` names; none if that is zero.
    pub fn table(self, at: usize) -> Option<Self> {
        match self.u16(at)? {
            0 => None,
            offset => self.from(offset.into()),
        }
    }
}

/// A font's tables.
#[derive(Clone, Copy, Debug)]
pub struct Font<'a> {
    cmap: Data<'a>,
    /// Not a `bool`: its spare values would mark a font that isn't there, and
    /// room for one would no longer be all zeros.
    cmap_format: u16,
    loca: Data<'a>,
    loca_format: u16,
    glyf: Data<'a>,
    hmtx: Data<'a>,
    metrics: u16,
    pub(crate) glyphs: u16,
    /// Units to an em.
    pub units: u16,
    pub gdef: Data<'a>,
    pub gsub: Data<'a>,
    pub gpos: Data<'a>,
}

/// How many fonts a file holds: a collection's, or one.
pub fn count(file: &[u8]) -> usize {
    let data = Data(file);
    match data.u32(0) {
        Some(0x7474_6366) => data.u32(8).unwrap_or(0).min(64) as usize,
        Some(0x0001_0000) => 1,
        _ => 0,
    }
}

impl<'a> Font<'a> {
    /// Font `index` of a file; none if it lacks a table drawing needs.
    pub fn new(file: &'a [u8], index: usize) -> Option<Self> {
        let data = Data(file);
        let base = if data.u32(0)? == 0x7474_6366 {
            if index >= count(file) {
                return None;
            }
            data.u32(12 + 4 * index)? as usize
        } else if index == 0 {
            0
        } else {
            return None;
        };
        if data.u32(base)? != 0x0001_0000 {
            return None;
        }
        let tables = usize::from(data.u16(base + 4)?);
        let find = |tag: &[u8; 4]| {
            let record = (0..tables).map(|n| base + 12 + 16 * n).find(|&at| file.get(at..at + 4) == Some(tag))?;
            let from = data.u32(record + 8)? as usize;
            file.get(from..from.checked_add(data.u32(record + 12)? as usize)?).map(Data)
        };
        let (head, hhea, maxp, cmap) = (find(b"head")?, find(b"hhea")?, find(b"maxp")?, find(b"cmap")?);
        let units = head.u16(18)?;
        if !(16..=16384).contains(&units) {
            return None;
        }
        // The widest Unicode subtable: all planes before the first alone.
        let mut best: Option<(u16, Data<'a>)> = None;
        for n in 0..usize::from(cmap.u16(2)?) {
            let record = 4 + 8 * n;
            let platform = (cmap.u16(record)?, cmap.u16(record + 2)?);
            let table = cmap.from(cmap.u32(record + 4)? as usize)?;
            let format = table.u16(0)?;
            let unicode = platform.0 == 0 && platform.1 != 5 || matches!(platform, (3, 1 | 10));
            if unicode && matches!(format, 4 | 12) && best.is_none_or(|(had, _)| format > had) {
                best = Some((format, table));
            }
        }
        let (format, cmap) = best?;
        Some(Self {
            cmap,
            cmap_format: format,
            loca: find(b"loca")?,
            loca_format: head.u16(50)?,
            glyf: find(b"glyf")?,
            hmtx: find(b"hmtx")?,
            metrics: hhea.u16(34).filter(|&n| n != 0)?,
            glyphs: maxp.u16(4)?,
            units,
            gdef: find(b"GDEF").unwrap_or(Data::NONE),
            gsub: find(b"GSUB").unwrap_or(Data::NONE),
            gpos: find(b"GPOS").unwrap_or(Data::NONE),
        })
    }

    pub fn glyphs(&self) -> u16 {
        self.glyphs
    }

    /// The glyph `ch` has, if this font has one.
    pub fn glyph(&self, ch: char) -> Option<u16> {
        let glyph = if self.cmap_format == 12 { self.glyph_wide(ch as u32) } else { self.glyph_segment(ch as u32) }?;
        (glyph != 0 && glyph < self.glyphs).then_some(glyph)
    }

    fn glyph_wide(&self, c: u32) -> Option<u16> {
        let (mut low, mut high) = (0, self.cmap.u32(12)? as usize);
        while low < high {
            let middle = low + (high - low) / 2;
            let at = middle.checked_mul(12)?.checked_add(16)?;
            if self.cmap.u32(at + 4)? < c {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let at = low.checked_mul(12)?.checked_add(16)?;
        let first = self.cmap.u32(at)?;
        if low >= self.cmap.u32(12)? as usize || c < first {
            return None;
        }
        u16::try_from(self.cmap.u32(at + 8)?.checked_add(c - first)?).ok()
    }

    fn glyph_segment(&self, c: u32) -> Option<u16> {
        let c = u16::try_from(c).ok()?;
        let segments = usize::from(self.cmap.u16(6)?) / 2;
        let (mut low, mut high) = (0, segments);
        while low < high {
            let middle = (low + high) / 2;
            if self.cmap.u16(14 + 2 * middle)? < c { low = middle + 1 } else { high = middle }
        }
        if low == segments {
            return None;
        }
        let at = 16 + 2 * segments + 2 * low;
        let first = self.cmap.u16(at)?;
        if c < first {
            return None;
        }
        let delta = self.cmap.u16(at + 2 * segments)?;
        let range = at + 4 * segments;
        match self.cmap.u16(range)? {
            0 => Some(c.wrapping_add(delta)),
            offset => match self.cmap.u16(range + usize::from(offset) + 2 * usize::from(c - first))? {
                0 => None,
                glyph => Some(glyph.wrapping_add(delta)),
            },
        }
    }

    /// How far the pen moves over a glyph, in the font's units.
    pub fn advance(&self, glyph: u16) -> u16 {
        self.hmtx.u16(4 * usize::from(glyph.min(self.metrics - 1))).unwrap_or(0)
    }

    fn outline(&self, glyph: u16) -> Option<Data<'a>> {
        if glyph >= self.glyphs {
            return None;
        }
        let n = usize::from(glyph);
        let (from, to) = if self.loca_format != 0 {
            (self.loca.u32(4 * n)? as usize, self.loca.u32(4 * n + 4)? as usize)
        } else {
            (2 * usize::from(self.loca.u16(2 * n)?), 2 * usize::from(self.loca.u16(2 * n + 2)?))
        };
        self.glyf.0.get(from..to).filter(|data| !data.is_empty()).map(Data)
    }

    /// The smallest box, in the font's units with y upwards, that holds a
    /// glyph: left, bottom, right and top. None for one that draws nothing.
    pub fn bounds(&self, glyph: u16) -> Option<[i16; 4]> {
        let data = self.outline(glyph)?;
        let all = [data.i16(2)?, data.i16(4)?, data.i16(6)?, data.i16(8)?];
        (all[0] < all[2] && all[1] < all[3]).then_some(all)
    }

    /// Give `pen` a glyph's contours. None, with some of them perhaps given,
    /// if the glyph is damaged or refers to too many others.
    pub fn draw(&self, glyph: u16, pen: &mut impl Pen) -> Option<()> {
        let mut parts = 0;
        self.draw_part(glyph, [1 << 14, 0, 0, 1 << 14, 0, 0], 0, &mut parts, pen)
    }

    fn draw_part(&self, glyph: u16, place: [i32; 6], depth: u8, parts: &mut u8, pen: &mut impl Pen) -> Option<()> {
        let Some(data) = self.outline(glyph) else { return (glyph < self.glyphs).then_some(()) };
        *parts += 1;
        if depth > 5 || *parts > 64 {
            return None;
        }
        match data.i16(0)? {
            contours @ 0.. => simple(data, contours as usize, place, pen),
            _ => self.compound(data, place, depth, parts, pen),
        }
    }

    fn compound(&self, data: Data<'a>, place: [i32; 6], depth: u8, parts: &mut u8, pen: &mut impl Pen) -> Option<()> {
        const WORDS: u16 = 1;
        const OFFSETS: u16 = 2;
        const SCALE: u16 = 8;
        const MORE: u16 = 0x20;
        const SCALES: u16 = 0x40;
        const MATRIX: u16 = 0x80;
        let mut at = 10;
        loop {
            let (flags, glyph) = (data.u16(at)?, data.u16(at + 2)?);
            at += 4;
            let (x, y) = if flags & WORDS != 0 {
                at += 4;
                (data.i16(at - 4)?, data.i16(at - 2)?)
            } else {
                at += 2;
                (i16::from(data.u8(at - 2)? as i8), i16::from(data.u8(at - 1)? as i8))
            };
            // Points matched to points are not used by the fonts here.
            if flags & OFFSETS == 0 {
                return None;
            }
            let mut own = [1 << 14, 0, 0, 1 << 14, i32::from(x), i32::from(y)];
            let mut next = || { at += 2; data.i16(at - 2).map(i32::from) };
            if flags & SCALE != 0 {
                own[0] = next()?;
                own[3] = own[0];
            } else if flags & SCALES != 0 {
                (own[0], own[3]) = (next()?, next()?);
            } else if flags & MATRIX != 0 {
                (own[0], own[1], own[2], own[3]) = (next()?, next()?, next()?, next()?);
            }
            self.draw_part(glyph, combine(place, own), depth + 1, parts, pen)?;
            if flags & MORE == 0 {
                return Some(());
            }
        }
    }
}

/// `outer` after `inner`: both a 2.14 matrix and an offset.
fn combine(outer: [i32; 6], inner: [i32; 6]) -> [i32; 6] {
    let mul = |a: i32, b: i32| ((i64::from(a) * i64::from(b)) >> 14) as i32;
    [
        mul(outer[0], inner[0]).wrapping_add(mul(outer[2], inner[1])),
        mul(outer[1], inner[0]).wrapping_add(mul(outer[3], inner[1])),
        mul(outer[0], inner[2]).wrapping_add(mul(outer[2], inner[3])),
        mul(outer[1], inner[2]).wrapping_add(mul(outer[3], inner[3])),
        mul(outer[0], inner[4]).wrapping_add(mul(outer[2], inner[5])).wrapping_add(outer[4]),
        mul(outer[1], inner[4]).wrapping_add(mul(outer[3], inner[5])).wrapping_add(outer[5]),
    ]
}

/// Takes contours, in the font's units with y upwards. Each begins with
/// `begin`, and ends where it began.
pub trait Pen {
    fn begin(&mut self, to: (i32, i32));
    fn line(&mut self, to: (i32, i32));
    fn curve(&mut self, by: (i32, i32), to: (i32, i32));
}

fn simple(data: Data<'_>, contours: usize, place: [i32; 6], pen: &mut impl Pen) -> Option<()> {
    if contours == 0 {
        return Some(());
    }
    let points = usize::from(data.u16(10 + 2 * (contours - 1))?) + 1;
    let hints = usize::from(data.u16(10 + 2 * contours)?);
    let flags_at = 12 + 2 * contours + hints;
    // Flags, then x, then y, each as long as its flags say: find where the
    // second and third begin.
    let (mut at, mut left, mut xs) = (flags_at, points, 0);
    while left != 0 {
        let flag = data.u8(at)?;
        at += 1;
        let mut times = 1;
        if flag & 8 != 0 {
            times += usize::from(data.u8(at)?);
            at += 1;
        }
        let size = match (flag & 2 != 0, flag & 16 != 0) { (true, _) => 1, (false, true) => 0, _ => 2 };
        times = times.min(left);
        xs += size * times;
        left -= times;
    }
    let mut read = Points { data, flag_at: flags_at, x_at: at, y_at: at + xs, flag: 0, repeat: 0, x: 0, y: 0 };
    let map = |(x, y): (i32, i32)| {
        let sum = |a: i32, b: i32, c: i32| ((i64::from(a) * i64::from(x) + i64::from(b) * i64::from(y) + (1 << 13)) >> 14) as i32 + c;
        if place[..4] == [1 << 14, 0, 0, 1 << 14] { (x + place[4], y + place[5]) }
        else { (sum(place[0], place[2], place[4]), sum(place[1], place[3], place[5])) }
    };
    let middle = |a: (i32, i32), b: (i32, i32)| ((a.0 + b.0) / 2, (a.1 + b.1) / 2);
    let mut from = 0;
    for contour in 0..contours {
        let end = usize::from(data.u16(10 + 2 * contour)?) + 1;
        if end <= from || end > points {
            return None;
        }
        // A contour may begin off its curve: then with what follows, or
        // between the two.
        let first = read.next()?;
        let mut control = None;
        let mut start = None;
        let mut before_start = None;
        if first.1 {
            start = Some(map(first.0));
            pen.begin(map(first.0));
        } else {
            before_start = Some(map(first.0));
        }
        for _ in from + 1..end {
            let (point, on) = read.next()?;
            let point = map(point);
            let Some(_) = start else {
                let first_control = before_start?;
                let begin = if on { point } else { middle(first_control, point) };
                start = Some(begin);
                pen.begin(begin);
                control = (!on).then_some(point);
                continue;
            };
            match (control, on) {
                (None, true) => pen.line(point),
                (Some(by), true) => { pen.curve(by, point); control = None }
                (None, false) => control = Some(point),
                (Some(by), false) => { pen.curve(by, middle(by, point)); control = Some(point) }
            }
        }
        from = end;
        // Back to the start, through what came before it.
        let Some(start) = start else { continue };
        match (control, before_start) {
            (Some(by), Some(last)) => { pen.curve(by, middle(by, last)); pen.curve(last, start) }
            (Some(by), None) | (None, Some(by)) => pen.curve(by, start),
            (None, None) => pen.line(start),
        }
    }
    Some(())
}

/// A simple glyph's points, one after another.
struct Points<'a> {
    data: Data<'a>,
    flag_at: usize,
    x_at: usize,
    y_at: usize,
    flag: u8,
    repeat: u8,
    x: i32,
    y: i32,
}

impl Points<'_> {
    /// The next point, and whether it is on the curve.
    fn next(&mut self) -> Option<((i32, i32), bool)> {
        if self.repeat != 0 {
            self.repeat -= 1;
        } else {
            self.flag = self.data.u8(self.flag_at)?;
            self.flag_at += 1;
            if self.flag & 8 != 0 {
                self.repeat = self.data.u8(self.flag_at)?;
                self.flag_at += 1;
            }
        }
        let step = |at: &mut usize, short: bool, same: bool| {
            Some(match (short, same) {
                (true, positive) => {
                    *at += 1;
                    let by = i32::from(self.data.u8(*at - 1)?);
                    if positive { by } else { -by }
                }
                (false, true) => 0,
                (false, false) => { *at += 2; self.data.i16(*at - 2)?.into() }
            })
        };
        // At most 65,536 points of 16 bits each: the sums fit.
        self.x += step(&mut self.x_at, self.flag & 2 != 0, self.flag & 16 != 0)?;
        self.y += step(&mut self.y_at, self.flag & 4 != 0, self.flag & 32 != 0)?;
        Some(((self.x, self.y), self.flag & 1 != 0))
    }
}

/// 256ths of a pixel.
pub(crate) const FINE: i32 = 256;

/// Where and how large a glyph is drawn: pixels are `of` over `per` units
/// across and down, and the mask's top left pixel is `left`, `top` from the
/// glyph's origin, y downwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scale {
    pub across: u32,
    pub down: u32,
    /// What both are over.
    pub per: u32,
    /// 256ths of a pixel to the right.
    pub shift: u8,
    /// How strokes are fitted to pixels: `fit::ACROSS`, `fit::DOWN` and
    /// `fit::JOINS`.
    pub fit: u8,
}

impl Scale {
    pub(crate) fn fine(self, (x, y): (i32, i32)) -> (i32, i32) {
        let by = |v: i32, n: u32| (i64::from(v) * i64::from(n) * i64::from(FINE)).div_euclid(i64::from(self.per.max(1)))
            .clamp(-(1 << 24), 1 << 24) as i32;
        (by(x, self.across) + i32::from(self.shift), -by(y, self.down))
    }
}

/// Works outlines out into coverage: each edge adds, to the pixels it
/// passes, how much of them lies to its right.
pub struct Filler<'a> {
    cells: &'a mut [i32],
    width: usize,
    height: usize,
    left: i32,
    top: i32,
    fit: Fit,
    /// Columns to a pixel.
    wide: i32,
    at: (i32, i32),
    start: (i32, i32),
}

/// `cells` a mask of `width` x `height` needs.
pub const fn cells(width: u32, height: u32) -> usize {
    (width as usize + 2) * height as usize
}

impl<'a> Filler<'a> {
    /// None unless `cells` holds the mask at `left`, `top` of `width` x
    /// `height` pixels.
    pub fn new(cells: &'a mut [i32], (left, top, width, height): (i32, i32, u32, u32), fit: Fit) -> Option<Self> {
        let cells = cells.get_mut(..self::cells(width, height))?;
        cells.fill(0);
        Some(Self { cells, width: width as usize, height: height as usize, left, top, fit, wide: 1, at: (0, 0), start: (0, 0) })
    }

    /// The same with three columns to each pixel.
    pub fn thirds(cells: &'a mut [i32], (left, top, width, height): (i32, i32, u32, u32), fit: Fit) -> Option<Self> {
        Some(Self { wide: 3, ..Self::new(cells, (left, top, 3 * width, height), fit)? })
    }

    fn place(&self, point: (i32, i32)) -> (i32, i32) {
        let (x, y) = self.fit.fine(point);
        ((x - self.left * FINE) * self.wide, y - self.top * FINE)
    }

    fn edge(&mut self, a: (i32, i32), b: (i32, i32)) {
        if a.1 == b.1 {
            return;
        }
        // Downwards, and the way it really ran beside.
        let (from, to, way) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
        let (dx, dy) = (i64::from(to.0 - from.0), i64::from(to.1 - from.1));
        let across = |y: i32| from.0 + (i64::from(y - from.1) * dx).div_euclid(dy) as i32;
        let (first, last) = (from.1.max(0), to.1.min(self.height as i32 * FINE));
        let mut y = first;
        let mut x = if y == from.1 { from.0 } else { across(y) };
        while y < last {
            let row = y / FINE;
            let next = ((row + 1) * FINE).min(last);
            let end = if next == to.1 { to.0 } else { across(next) };
            self.sliver(row as usize, (x, y), (end, next), way);
            (x, y) = (end, next);
        }
    }

    /// An edge within one row of pixels.
    fn sliver(&mut self, row: usize, a: (i32, i32), b: (i32, i32), way: i32) {
        let most = self.width as i32 * FINE;
        let line = &mut self.cells[row * (self.width + 2)..][..self.width + 2];
        let mut add = |x0: i32, x1: i32, dy: i32| {
            // Within one column; past the edges counts at them.
            let (x0, x1) = (x0.clamp(0, most), x1.clamp(0, most));
            let column = (x0.min(x1) / FINE) as usize;
            let part = dy * (x0 + x1 - 2 * column as i32 * FINE);
            line[column] += way * (2 * FINE * dy - part);
            line[column + 1] += way * part;
        };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (low, high) = (a.0.min(b.0), a.0.max(b.0));
        if low.div_euclid(FINE) == (high - 1).div_euclid(FINE) || dx == 0 || high <= 0 || low >= most {
            return add(a.0, b.0, dy);
        }
        // Column by column, from the side it starts at.
        let (mut x, mut y) = (a.0, 0);
        while x != b.0 {
            let next = if dx > 0 { ((x.div_euclid(FINE) + 1) * FINE).min(b.0) } else { (((x - 1).div_euclid(FINE)) * FINE).max(b.0) };
            let end = if next == b.0 { dy } else { (i64::from(next - a.0) * i64::from(dy) / i64::from(dx)) as i32 };
            add(x, next, end - y);
            (x, y) = (next, end);
        }
    }

    /// Write how much of each pixel is covered, in 255ths.
    pub fn finish(self, mask: &mut [u8]) {
        for (row, out) in self.cells.chunks_exact(self.width + 2).zip(mask.chunks_exact_mut(self.width.max(1))) {
            let mut sum = 0;
            for (cell, out) in row.iter().zip(out) {
                sum += cell;
                // Contours may overlap: more than all is all.
                *out = ((sum.unsigned_abs() * 255 + (FINE * FINE) as u32) / (2 * FINE * FINE) as u32).min(255) as u8;
            }
        }
    }
}

impl Pen for Filler<'_> {
    fn begin(&mut self, to: (i32, i32)) {
        self.at = self.place(to);
        self.start = self.at;
    }

    fn line(&mut self, to: (i32, i32)) {
        let to = self.place(to);
        self.edge(self.at, to);
        self.at = to;
    }

    fn curve(&mut self, by: (i32, i32), to: (i32, i32)) {
        let (from, by, to) = (self.at, self.place(by), self.place(to));
        // Straight pieces, off by at most an eighth of a pixel.
        let bend = (from.0 - 2 * by.0 + to.0).unsigned_abs().max((from.1 - 2 * by.1 + to.1).unsigned_abs());
        let mut pieces = 1i64;
        while u64::from(bend) > (FINE as u64 / 2) * (pieces * pieces) as u64 && pieces < 64 {
            pieces *= 2;
        }
        let along = |a: i32, b: i32, c: i32, t: i64| {
            let s = pieces - t;
            ((i64::from(a) * s * s + 2 * i64::from(b) * s * t + i64::from(c) * t * t) / (pieces * pieces)) as i32
        };
        for t in 1..=pieces {
            let next = (along(from.0, by.0, to.0, t), along(from.1, by.1, to.1, t));
            self.edge(self.at, next);
            self.at = next;
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The fonts WolfOS starts with.
    pub static FONTS: &[u8] = include_bytes!("../../boot/wolf-fonts.ttc");

    pub fn font_with(ch: char) -> Font<'static> {
        (0..count(FONTS)).filter_map(|n| Font::new(FONTS, n)).find(|font| font.glyph(ch).is_some()).unwrap()
    }

    fn mask(font: &Font<'_>, glyph: u16, size: u32) -> (u32, Vec<u8>) {
        let scale = Scale { across: size, down: size, per: font.units.into(), shift: 0, fit: 0 };
        let area = Fit::none(scale).pixels(font.bounds(glyph).unwrap());
        let mut room = vec![0; cells(area.2, area.3)];
        let mut filler = Filler::new(&mut room, area, Fit::none(scale)).unwrap();
        font.draw(glyph, &mut filler).unwrap();
        let mut mask = vec![0; (area.2 * area.3) as usize];
        filler.finish(&mut mask);
        (area.2, mask)
    }

    #[test]
    fn the_fonts_have_the_scripts_they_are_there_for() {
        assert_eq!(count(FONTS), 30);
        for n in 0..30 {
            let font = Font::new(FONTS, n).unwrap();
            assert_eq!(font.units, 256);
        }
        for ch in "aéşİΩЖ漢字かな한글ابאבकিঅਅઅஅఅಅഅกລԱა→☺⠿ଅአᎠ∑ℵⅣසកကཀܐᠠ😀🫠🇹🧑𝄞𝔸".chars() {
            let font = font_with(ch);
            assert_ne!(font.glyph(ch).unwrap(), 0, "{ch}");
        }
        assert!(Font::new(FONTS, 0).unwrap().glyph('漢').is_none());
        assert!(Font::new(FONTS, 30).is_none() && Font::new(b"", 0).is_none() && count(b"OTTO0000") == 0);
    }

    #[test]
    fn a_box_covers_its_pixels_exactly() {
        let scale = Scale { across: 1, down: 1, per: 4, shift: 0, fit: 0 };
        let mut room = vec![0; cells(4, 3)];
        // Two and a half pixels wide from the first's middle, two tall; then
        // a hole of one pixel, the other way around.
        let mut filler = Filler::new(&mut room, (0, -2, 4, 3), Fit::none(scale)).unwrap();
        for (contour, way) in [([(2, 0), (12, 0), (12, 8), (2, 8)], 1), ([(4, 4), (4, 8), (8, 8), (8, 4)], 1)] {
            let _: i32 = way;
            filler.begin(contour[0]);
            for &point in &contour[1..] { filler.line(point); }
            filler.line(contour[0]);
        }
        let mut mask = [9; 12];
        filler.finish(&mut mask);
        assert_eq!(mask, [128, 0, 255, 0, 128, 255, 255, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn glyphs_are_drawn_whole_at_every_size() {
        for ch in "漢あ한बשع".chars() {
            let font = font_with(ch);
            let glyph = font.glyph(ch).unwrap();
            // The part of the em covered hardly depends on the size.
            let share = |size: u32| {
                let (_, mask) = mask(&font, glyph, size);
                mask.iter().map(|&c| u64::from(c)).sum::<u64>() as f64 / 255.0 / f64::from(size * size)
            };
            let large = share(200);
            assert!(large > 0.05 && large < 0.6, "{ch} {large}");
            for size in [9, 13, 20, 40, 80] {
                assert!((share(size) - large).abs() < 0.02, "{ch} at {size}: {} {large}", share(size));
            }
        }
    }

    #[test]
    fn every_glyph_can_be_drawn_and_a_damaged_font_is_only_missing() {
        struct Count(usize);
        impl Pen for Count {
            fn begin(&mut self, _: (i32, i32)) {}
            fn line(&mut self, _: (i32, i32)) { self.0 += 1 }
            fn curve(&mut self, _: (i32, i32), _: (i32, i32)) { self.0 += 1 }
        }
        let mut pen = Count(0);
        for n in 0..count(FONTS) {
            let font = Font::new(FONTS, n).unwrap();
            for glyph in 0..font.glyphs() {
                assert!(font.draw(glyph, &mut pen).is_some(), "{n} {glyph}");
            }
        }
        assert!(pen.0 > 1_000_000);
        // Bytes changed all over the smallest fonts, and files cut short.
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut random = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed as usize % n };
        let end = 700_000;
        for round in 0..300 {
            let mut file = FONTS[..end].to_vec();
            for _ in 0..200 {
                let at = if round % 3 == 0 { random(6000) } else { random(end) };
                file[at] = random(256) as u8;
            }
            file.truncate(end - random(end / 2));
            let Some(font) = Font::new(&file, round % 14) else { continue };
            for _ in 0..40 {
                let glyph = random(usize::from(font.glyphs()) + 2) as u16;
                font.glyph(char::from_u32(random(0x3000) as u32).unwrap());
                font.advance(glyph);
                if let Some(bounds) = font.bounds(glyph) {
                    let scale = Scale { across: 9, down: 9, per: font.units.into(), shift: 0, fit: 0 };
                    let area = Fit::none(scale).pixels(bounds);
                    let area = (area.0, area.1, area.2.min(64), area.3.min(64));
                    let mut room = vec![0; cells(area.2, area.3)];
                    let mut filler = Filler::new(&mut room, area, Fit::none(scale)).unwrap();
                    let _ = font.draw(glyph, &mut filler);
                }
            }
        }
    }
}
