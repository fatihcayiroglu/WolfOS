//! Memory as shaders see it: textures and how they are sampled, buffers, and
//! what shaders write themselves.

use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use crate::blocks;
use crate::format::{self, Tables};
use crate::math::{floor, log2, root};

/// Bytes that more than one part of the pipeline may see.
pub type Memory<'a> = &'a [Cell<u8>];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dimension {
    Buffer,
    One,
    Two,
    Three,
    Cube,
}

/// One size of a texture.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Level {
    pub at: usize,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    /// Bytes from one row (of blocks) to the next, and from one slice.
    pub row: usize,
    pub slice: usize,
}

/// A view of a texture or of a buffer of texels.
pub struct Texture<'a> {
    pub memory: Memory<'a>,
    pub format: u32,
    pub dimension: Dimension,
    pub levels: Vec<Level>,
    /// Bytes from one layer of an array to the next, and how many there are; a
    /// cube has six.
    pub layer: usize,
    pub layers: u32,
    pub is_array: bool,
    /// The block that was read last.
    pub last: RefCell<(usize, blocks::Block)>,
}

/// D3D11's `D3D11_SAMPLER_DESC`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sampler {
    /// Straight lines between texels when they are small, large, and between
    /// two sizes.
    pub min: bool,
    pub mag: bool,
    pub mip: bool,
    /// More than one place along the longer side of what a pixel covers.
    pub probes: u32,
    pub compare: Option<u32>,
    /// 1: wrap, 2: mirror, 3: clamp, 4: border, 5: mirror once.
    pub address: [u32; 3],
    pub bias: f32,
    pub least: f32,
    pub most: f32,
    pub border: [f32; 4],
}
impl Default for Sampler {
    /// What is used where a program sets none.
    fn default() -> Self {
        Self { min: true, mag: true, mip: true, probes: 1, compare: None, address: [3; 3], bias: 0.0, least: 0.0, most: f32::MAX, border: [0.0; 4] }
    }
}

/// D3D11's eight comparisons.
pub fn holds(comparison: u32, new: f32, old: f32) -> bool {
    match comparison {
        1 => false,
        2 => new < old,
        3 => new == old,
        4 => new <= old,
        5 => new > old,
        6 => new != old,
        7 => new >= old,
        _ => true,
    }
}

/// A place along one side: the texel, or none for the border.
#[inline]
fn wrap(at: i32, size: i32, address: u32) -> Option<i32> {
    match address {
        3 => Some(at.clamp(0, size - 1)),
        1 => Some(at.rem_euclid(size)),
        2 => {
            let at = at.rem_euclid(2 * size);
            Some(if at < size { at } else { 2 * size - 1 - at })
        }
        4 => (0..size).contains(&at).then_some(at),
        _ => Some((if at < 0 { -1 - at } else { at }).min(size - 1)),
    }
}
/// Whole numbers of places far away, which wrap as they should.
#[inline]
fn near(at: f32) -> i32 {
    at as i32
}

/// Which side of a cube a direction leaves by, and where, from -1 to 1.
pub fn face([x, y, z]: [f32; 3]) -> (u32, [f32; 2]) {
    let (ax, ay, az) = (x.abs(), y.abs(), z.abs());
    let side = if ax >= ay && ax >= az {
        if x >= 0.0 { 0 } else { 1 }
    } else if ay >= az {
        if y >= 0.0 { 2 } else { 3 }
    } else if z >= 0.0 {
        4
    } else {
        5
    };
    (side, on_face(side, [x, y, z]))
}
fn on_face(side: u32, [x, y, z]: [f32; 3]) -> [f32; 2] {
    let (u, v, by) = match side {
        0 => (-z, -y, x),
        1 => (z, -y, -x),
        2 => (x, z, y),
        3 => (x, -z, -y),
        4 => (x, -y, z),
        _ => (-x, -y, -z),
    };
    [u / by, v / by]
}

impl Texture<'_> {
    /// A texel of a level: which slice or layer, or nothing outside.
    pub fn texel(&self, tables: &Tables, level: &Level, x: i32, y: i32, z: i32) -> Option<[u32; 4]> {
        let deep = self.dimension == Dimension::Three;
        if x < 0 || y < 0 || z < 0 || x as u32 >= level.width || y as u32 >= level.height || z as u32 >= if deep { level.depth } else { self.layers } {
            return None;
        }
        let block = format::block(self.format);
        let size = format::size(self.format);
        let slice = z as usize * if deep { level.slice } else { self.layer };
        let at = level.at + slice + (y as u32 / block) as usize * level.row + (x as u32 / block) as usize * size;
        let cells = self.memory.get(at..at + size)?;
        if block == 1 {
            let mut bytes = [0; 16];
            for (to, from) in bytes.iter_mut().zip(cells) {
                *to = from.get();
            }
            return Some(format::read(self.format, &bytes[..size], tables));
        }
        let mut last = self.last.borrow_mut();
        if last.0 != at {
            let mut bytes = [0; 16];
            for (to, from) in bytes.iter_mut().zip(cells) {
                *to = from.get();
            }
            *last = (at, read_block(self.format, &bytes));
        }
        Some(last.1[(y as usize & 3) * 4 + (x as usize & 3)].map(f32::to_bits))
    }
    /// The biggest level there is, and how many.
    pub fn first(&self) -> Level {
        self.levels.first().copied().unwrap_or_default()
    }

    fn floats(&self, tables: &Tables, level: &Level, s: &Sampler, at: [i32; 3], layer: Option<u32>) -> [f32; 4] {
        let sides = [level.width as i32, level.height as i32, level.depth as i32];
        let deep = self.dimension == Dimension::Three;
        let used = match self.dimension {
            Dimension::One | Dimension::Buffer => 1,
            Dimension::Three => 3,
            _ => 2,
        };
        let mut to = [0; 3];
        for n in 0..used {
            match wrap(at[n], sides[n], s.address[n]) {
                Some(place) => to[n] = place,
                None => return s.border,
            }
        }
        let z = if deep { to[2] } else { layer.unwrap_or(0) as i32 };
        self.texel(tables, level, to[0], to[1], z).unwrap_or_default().map(f32::from_bits)
    }

    /// At one level; `straight` between the texels round the place.
    fn at_level(&self, tables: &Tables, level: &Level, s: &Sampler, place: [f32; 3], layer: Option<u32>, offset: [i8; 3], straight: bool, reference: Option<f32>) -> [f32; 4] {
        let sides = [level.width as f32, level.height as f32, level.depth as f32];
        let compared = |texel: [f32; 4]| match reference {
            // A comparison, then the mean of the answers.
            Some(reference) => [f32::from(u8::from(holds(s.compare.unwrap_or(8), reference, texel[0]))), 0.0, 0.0, 0.0],
            None => texel,
        };
        if !straight {
            let at = core::array::from_fn(|n| near(floor(place[n] * sides[n])).wrapping_add(offset[n].into()));
            return compared(self.floats(tables, level, s, at, layer));
        }
        let dims = match self.dimension {
            Dimension::One | Dimension::Buffer => 1,
            Dimension::Three => 3,
            _ => 2,
        };
        let mut low = [0; 3];
        let mut part = [0.0f32; 3];
        for n in 0..dims {
            let at = place[n] * sides[n] - 0.5;
            let whole = floor(at);
            low[n] = near(whole).wrapping_add(offset[n].into());
            part[n] = at - whole;
        }
        let mut out = [0.0; 4];
        for corner in 0..1 << dims {
            let mut weight = 1.0;
            let mut at = low;
            for n in 0..dims {
                if corner >> n & 1 == 1 {
                    at[n] = at[n].wrapping_add(1);
                    weight *= part[n];
                } else {
                    weight *= 1.0 - part[n];
                }
            }
            // Also what counts for nothing may be no number.
            if weight != 0.0 {
                let texel = compared(self.floats(tables, level, s, at, layer));
                out.iter_mut().zip(texel).for_each(|(o, t)| *o += t * weight);
            }
        }
        out
    }

    /// The layer and the place on it: the last coordinate of an array is its
    /// layer, and a cube's direction has a side and a place on it.
    fn place(&self, c: [f32; 4]) -> ([f32; 3], Option<u32>) {
        let nearest = |v: f32, most: u32| (crate::math::round(v).max(0.0) as u32).min(most.saturating_sub(1));
        match (self.dimension, self.is_array) {
            (Dimension::One | Dimension::Buffer, true) => ([c[0], 0.0, 0.0], Some(nearest(c[1], self.layers))),
            (Dimension::Two, true) => ([c[0], c[1], 0.0], Some(nearest(c[2], self.layers))),
            (Dimension::Cube, array) => {
                let (side, [u, v]) = face([c[0], c[1], c[2]]);
                let cube = if array { nearest(c[3], self.layers / 6) } else { 0 };
                ([u * 0.5 + 0.5, v * 0.5 + 0.5, 0.0], Some(cube * 6 + side))
            }
            _ => ([c[0], c[1], c[2]], None),
        }
    }
    /// A sampler for a cube does not leave the side it is on.
    fn sampler(&self, s: &Sampler) -> Sampler {
        if self.dimension == Dimension::Cube { Sampler { address: [3; 3], ..*s } } else { *s }
    }

    /// Sample at a level of detail that is known.
    pub fn sample(&self, tables: &Tables, s: &Sampler, c: [f32; 4], lod: f32, offset: [i8; 3], reference: Option<f32>) -> [f32; 4] {
        let s = &self.sampler(s);
        let (place, layer) = self.place(c);
        self.sample_place(tables, s, place, layer, lod.max(s.least).min(s.most), offset, reference)
    }
    fn sample_place(&self, tables: &Tables, s: &Sampler, place: [f32; 3], layer: Option<u32>, lod: f32, offset: [i8; 3], reference: Option<f32>) -> [f32; 4] {
        let Some(last) = self.levels.len().checked_sub(1) else { return [0.0; 4] };
        let straight = if lod > 0.0 { s.min } else { s.mag };
        let lod = if lod.is_nan() { 0.0 } else { lod.clamp(0.0, last as f32) };
        let one = |level: usize| self.at_level(tables, &self.levels[level.min(last)], s, place, layer, offset, straight, reference);
        if !s.mip {
            return one(floor(lod + 0.5) as usize);
        }
        let (low, part) = (floor(lod), lod - floor(lod));
        let first = one(low as usize);
        if part == 0.0 {
            return first;
        }
        let second = one(low as usize + 1);
        core::array::from_fn(|n| first[n] + (second[n] - first[n]) * part)
    }

    /// How far a place moves on the biggest level, for a step to the right and
    /// one down.
    fn steps(&self, c: [f32; 4], dx: [f32; 3], dy: [f32; 3]) -> [[f32; 3]; 2] {
        let level = self.first();
        let sides = [level.width as f32, level.height as f32, level.depth as f32];
        let scaled = |d: [f32; 3], count: usize| core::array::from_fn(|n| if n < count { d[n] * sides[n] } else { 0.0 });
        match self.dimension {
            Dimension::One | Dimension::Buffer => [scaled(dx, 1), scaled(dy, 1)],
            Dimension::Two => [scaled(dx, 2), scaled(dy, 2)],
            Dimension::Three => [scaled(dx, 3), scaled(dy, 3)],
            Dimension::Cube => {
                let here = [c[0], c[1], c[2]];
                let (side, [u, v]) = face(here);
                [dx, dy].map(|d| {
                    let [u2, v2] = on_face(side, core::array::from_fn(|n| here[n] + d[n]));
                    [(u2 - u) * 0.5 * sides[0], (v2 - v) * 0.5 * sides[1], 0.0]
                })
            }
        }
    }
    /// The level of detail, before the sampler's limits.
    pub fn detail(&self, c: [f32; 4], dx: [f32; 3], dy: [f32; 3]) -> f32 {
        let long = |v: [f32; 3]| v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
        let [x, y] = self.steps(c, dx, dy);
        // Half the logarithm of the square.
        log2(long(x).max(long(y))) * 0.5
    }
    /// Sample what a pixel covers.
    pub fn sample_over(&self, tables: &Tables, s: &Sampler, c: [f32; 4], [dx, dy]: [[f32; 3]; 2], bias: f32, limit: f32, offset: [i8; 3], reference: Option<f32>) -> [f32; 4] {
        let limited = |lod: f32| (lod + s.bias + bias).max(s.least).max(limit).min(s.most);
        if s.probes <= 1 || self.dimension == Dimension::Cube {
            return self.sample(tables, s, c, limited(self.detail(c, dx, dy)), offset, reference);
        }
        let long = |v: [f32; 3]| root(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
        let [x, y] = self.steps(c, dx, dy);
        let (x, y) = (long(x), long(y));
        let (longer, shorter, along) = if x >= y { (x, y, dx) } else { (y, x, dy) };
        let most = s.probes as f32;
        let ratio = if shorter > 0.0 { crate::math::ceil(longer / shorter).min(most) } else { most };
        let count = if longer > 1.0 && ratio.is_finite() { ratio.max(1.0) } else { 1.0 };
        let lod = limited(log2(longer / count));
        let (place, layer) = self.place(c);
        let mut out = [0.0; 4];
        for n in 0..count as u32 {
            let by = (n as f32 + 0.5) / count - 0.5;
            let place = core::array::from_fn(|k| place[k] + along[k] * by);
            let one = self.sample_place(tables, s, place, layer, lod, offset, reference);
            out.iter_mut().zip(one).for_each(|(o, v)| *o += v / count);
        }
        out
    }
    /// One channel of the four texels a straight line would use, in the order
    /// Direct3D has them.
    pub fn gather(&self, tables: &Tables, s: &Sampler, c: [f32; 4], channel: usize, offset: [i32; 2], reference: Option<f32>) -> [u32; 4] {
        let s = &self.sampler(s);
        let (place, layer) = self.place(c);
        let Some(level) = self.levels.first() else { return [0; 4] };
        let low = [place[0] * level.width as f32 - 0.5, place[1] * level.height as f32 - 0.5].map(|v| near(floor(v)));
        [[0, 1], [1, 1], [1, 0], [0, 0]].map(|[x, y]: [i32; 2]| {
            let at = [low[0].wrapping_add(x + offset[0]), low[1].wrapping_add(y + offset[1]), 0];
            let texel = self.floats(tables, level, s, at, layer);
            match reference {
                Some(reference) => f32::from(u8::from(holds(s.compare.unwrap_or(8), reference, texel[0]))).to_bits(),
                None => texel[channel].to_bits(),
            }
        })
    }
}

fn read_block(format: u32, bytes: &[u8; 16]) -> blocks::Block {
    let kind = match format {
        70..=72 => 1,
        73..=75 => 2,
        76..=78 => 3,
        79..=81 => 4,
        82..=84 => 5,
        94..=96 => 6,
        _ => 7,
    };
    let mut block = blocks::read(kind, bytes, matches!(format, 81 | 84 | 96));
    if matches!(format, 72 | 75 | 78 | 99) {
        for texel in &mut block {
            for one in &mut texel[..3] {
                *one = format::from_srgb(*one);
            }
        }
    }
    block
}

/// Memory of whole words or records, for shaders that name bytes.
pub struct Buffer<'a> {
    pub memory: Memory<'a>,
    /// Bytes of a record, or 0.
    pub record: u32,
    /// How many were added by the shaders themselves.
    pub counter: Option<&'a Cell<u32>>,
}
impl Buffer<'_> {
    pub fn get(&self, at: usize) -> u32 {
        match self.memory.get(at..at.saturating_add(4)) {
            Some(b) => u32::from_le_bytes([b[0].get(), b[1].get(), b[2].get(), b[3].get()]),
            None => 0,
        }
    }
    pub fn put(&self, at: usize, value: u32) {
        if let Some(cells) = self.memory.get(at..at.saturating_add(4)) {
            cells.iter().zip(value.to_le_bytes()).for_each(|(c, b)| c.set(b));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(format: u32, width: u32, height: u32, memory: &[Cell<u8>]) -> Texture<'_> {
        let row = width as usize * format::size(format);
        let level = Level { at: 0, width, height, depth: 1, row, slice: memory.len() };
        Texture { memory, format, dimension: Dimension::Two, levels: vec![level], layer: memory.len(), layers: 1, is_array: false, last: RefCell::new((usize::MAX, [[0.0; 4]; 16])) }
    }
    fn cells(from: &mut [u8]) -> &[Cell<u8>] {
        Cell::from_mut(from).as_slice_of_cells()
    }

    #[test]
    fn straight_lines_between_texels() {
        let tables = Tables::default();
        let mut bytes = [0, 255, 255, 0];
        let texture = of(61, 2, 2, cells(&mut bytes));
        let s = Sampler::default();
        let at = |s: &Sampler, x: f32, y: f32| texture.sample(&tables, s, [x, y, 0.0, 0.0], 0.0, [0; 3], None)[0];
        assert_eq!((at(&s, 0.25, 0.25), at(&s, 0.75, 0.25), at(&s, 0.5, 0.25), at(&s, 0.5, 0.5)), (0.0, 1.0, 0.5, 0.5));
        assert_eq!((at(&s, -3.0, 0.25), at(&s, 9.0, 0.25)), (0.0, 1.0));
        let wrapped = Sampler { address: [1; 3], ..s };
        assert_eq!((at(&wrapped, 0.0, 0.25), at(&wrapped, 1.75, 0.25)), (0.5, 1.0));
        let point = Sampler { min: false, mag: false, mip: false, address: [4; 3], border: [0.3; 4], ..s };
        assert_eq!((at(&point, 0.49, 0.1), at(&point, 0.51, 0.1), at(&point, 1.01, 0.1)), (0.0, 1.0, 0.3));
        let mirror = Sampler { address: [2; 3], ..point };
        assert_eq!((at(&mirror, 1.1, 0.1), at(&mirror, 1.9, 0.1), at(&mirror, -0.1, 0.1)), (1.0, 0.0, 0.0));
    }

    #[test]
    fn comparisons_are_mixed_after_they_are_made() {
        let tables = Tables::default();
        let mut bytes = [0, 255, 0, 255];
        let texture = of(61, 2, 2, cells(&mut bytes));
        let s = Sampler { compare: Some(4), ..Sampler::default() };
        let at = |x: f32, reference: f32| texture.sample(&tables, &s, [x, 0.5, 0.0, 0.0], 0.0, [0; 3], Some(reference))[0];
        assert_eq!((at(0.5, 0.5), at(0.75, 0.5), at(0.25, 0.5), at(0.25, 0.0)), (0.5, 1.0, 0.0, 1.0));
    }

    #[test]
    fn every_side_of_a_cube() {
        let sides = [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]];
        for (n, to) in sides.into_iter().enumerate() {
            assert_eq!(face(to), (n as u32, face(to).1));
            assert_eq!(face(to).1.map(f32::abs), [0.0, 0.0]);
        }
        // To the right and up on the side that is looked at along z.
        assert_eq!(face([0.5, 0.25, 1.0]), (4, [0.5, -0.25]));
        assert_eq!(face([1.0, 0.25, 0.5]), (0, [-0.5, -0.25]));
    }

    #[test]
    fn detail_follows_the_size_of_a_pixel() {
        let mut bytes = [0; 256];
        let texture = of(61, 16, 16, cells(&mut bytes));
        let detail = |dx: f32, dy: f32| texture.detail([0.0; 4], [dx, 0.0, 0.0], [0.0, dy, 0.0]);
        assert!((detail(1.0 / 16.0, 1.0 / 16.0)).abs() < 1e-6);
        assert!((detail(1.0 / 4.0, 0.0) - 2.0).abs() < 1e-6);
        assert!((detail(0.0, 1.0 / 32.0) + 1.0).abs() < 1e-6);
    }

    #[test]
    fn nothing_is_read_outside() {
        let tables = Tables::default();
        let mut bytes = [9; 16];
        let texture = of(71, 8, 4, cells(&mut bytes));
        let level = texture.first();
        assert!(texture.texel(&tables, &level, 7, 3, 0).is_some());
        for (x, y, z) in [(8, 0, 0), (0, 4, 0), (0, 0, 1), (-1, 0, 0)] {
            assert_eq!(texture.texel(&tables, &level, x, y, z), None);
        }
        // A level that says more than there is.
        assert_eq!(texture.texel(&tables, &Level { height: 400, ..level }, 0, 399, 0), None);
        let buffer = Buffer { memory: texture.memory, record: 0, counter: None };
        assert_eq!((buffer.get(12), buffer.get(13), buffer.get(usize::MAX)), (0x0909_0909, 0, 0));
    }
}
