//! How textures lie in memory, and what is done with them without shaders:
//! copies, clearing, and making the smaller sizes.

use alloc::vec::Vec;
use core::cell::Cell;

use crate::format::{self, Seen, Tables};
use crate::texture::{Level, Memory};

/// All sizes of all layers, one after the other: every layer with its sizes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Layout {
    pub format: u32,
    pub levels: Vec<Level>,
    pub layers: u32,
    /// Bytes of one layer with all its sizes.
    pub layer: usize,
}
/// A part of a texture: from (left, top, front) to before (right, bottom, back).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Part {
    pub from: [u32; 3],
    pub to: [u32; 3],
}

/// How many sizes there are down to one texel.
pub fn levels_of([width, height, depth]: [u32; 3]) -> u32 {
    32 - width.max(height).max(depth).max(1).leading_zeros()
}

impl Layout {
    /// None if it would be larger than a program's memory. No levels means all.
    pub fn new(format: u32, sides: [u32; 3], levels: u32, layers: u32) -> Option<Self> {
        let all = levels_of(sides);
        let count = if levels == 0 { all } else { levels };
        let (size, block) = (format::size(format), format::block(format));
        if size == 0 || sides.contains(&0) || layers == 0 || count > all {
            return None;
        }
        let mut layout = Self { format, levels: Vec::new(), layers, layer: 0 };
        for n in 0..count {
            let [width, height, depth] = sides.map(|s| (s >> n).max(1));
            let row = (width.div_ceil(block) as usize).checked_mul(size)?;
            let slice = row.checked_mul(height.div_ceil(block) as usize)?;
            layout.levels.push(Level { at: layout.layer, width, height, depth, row, slice });
            // Every size begins where numbers of any kind may.
            layout.layer = layout.layer.checked_add(slice.checked_mul(depth as usize)?.checked_next_multiple_of(16)?)?;
        }
        layout.bytes().map(|_| layout)
    }
    fn bytes(&self) -> Option<usize> {
        self.layer.checked_mul(self.layers as usize).filter(|n| *n < 1 << 31)
    }
    pub fn size(&self) -> usize {
        self.layer * self.layers as usize
    }
    /// The size and where it begins of a subresource, as Direct3D numbers them.
    pub fn sub(&self, number: u32) -> Option<(Level, usize)> {
        let levels = self.levels.len() as u32;
        let (level, layer) = (number % levels, number / levels);
        let mut found = self.levels[level as usize];
        found.at += layer as usize * self.layer;
        (layer < self.layers).then_some((found, level as usize))
    }
    /// All of a size, in whole blocks.
    pub fn whole(&self, level: &Level) -> Part {
        let block = format::block(self.format);
        Part { from: [0; 3], to: [level.width.next_multiple_of(block), level.height.next_multiple_of(block), level.depth] }
    }
    /// Rows of blocks of a part, as bytes in memory: (at, count) for each row,
    /// slice after slice; or nothing if the part is not in it.
    fn rows(&self, level: &Level, part: Part) -> Option<impl Iterator<Item = (usize, usize)> + use<>> {
        let block = format::block(self.format);
        let whole = self.whole(level);
        if (0..3).any(|c| part.from[c] >= part.to[c] || part.to[c] > whole.to[c]) || (0..2).any(|c| !part.from[c].is_multiple_of(block)) {
            return None;
        }
        let size = format::size(self.format);
        let [left, top, front] = part.from;
        let count = ((part.to[0] - left).div_ceil(block) as usize) * size;
        let level = *level;
        let first = level.at + (left / block) as usize * size;
        Some((front..part.to[2]).flat_map(move |z| (top / block..part.to[1].div_ceil(block)).map(move |y| (first + z as usize * level.slice + y as usize * level.row, count))))
    }
}

/// Bring memory of a program's own into a part. `row` and `slice` are how far
/// its rows and slices lie apart. `read` gives as many bytes from a place on.
pub fn update<'a>(memory: Memory, layout: &Layout, number: u32, part: Option<Part>, row: usize, slice: usize, read: impl Fn(usize, usize) -> &'a [u8]) -> bool {
    let Some((level, _)) = layout.sub(number) else { return false };
    let part = part.unwrap_or(layout.whole(&level));
    let Some(rows) = layout.rows(&level, part) else { return false };
    let high = (part.to[1] - part.from[1]).div_ceil(format::block(layout.format)) as usize;
    for (n, (at, count)) in rows.enumerate() {
        let from = read(n / high * slice + n % high * row, count);
        if let Some(to) = memory.get(at..at + count) {
            to.iter().zip(from).for_each(|(t, f)| t.set(*f));
        }
    }
    true
}

/// Copy a part of one to a place in another, or in itself where they do not
/// meet.
pub fn copy(to: (Memory, &Layout, u32), at: [u32; 3], from: (Memory, &Layout, u32), part: Option<Part>) -> bool {
    let (Some((into, _)), Some((level, _))) = (to.1.sub(to.2), from.1.sub(from.2)) else { return false };
    let part = part.unwrap_or(from.1.whole(&level));
    // Blocks may be written as single texels of the same size and back.
    let (ours, theirs) = (format::block(to.1.format), format::block(from.1.format));
    if format::size(to.1.format) != format::size(from.1.format) {
        return false;
    }
    let units = |c: usize| {
        let long = part.to[c].saturating_sub(part.from[c]);
        if c < 2 { long.div_ceil(theirs) * ours } else { long }
    };
    let end = |c: usize| at[c].checked_add(units(c));
    let (Some(x), Some(y), Some(z)) = (end(0), end(1), end(2)) else { return false };
    let (Some(targets), Some(sources)) = (to.1.rows(&into, Part { from: at, to: [x, y, z] }), from.1.rows(&level, part)) else { return false };
    for ((t, count), (f, _)) in targets.zip(sources) {
        copy_bytes(to.0, t, from.0, f, count);
    }
    true
}
/// The same for plain bytes; what is not there is left out.
pub fn copy_bytes(to: Memory, at: usize, from: Memory, first: usize, count: usize) {
    let (Some(to), Some(from)) = (to.get(at..at.saturating_add(count)), from.get(first..first.saturating_add(count))) else { return };
    if core::ptr::eq(to.as_ptr(), from.as_ptr()) {
        return;
    }
    // Backwards if it lies behind itself.
    if from.as_ptr_range().contains(&to.as_ptr()) {
        to.iter().zip(from).rev().for_each(|(t, f)| t.set(f.get()));
    } else {
        to.iter().zip(from).for_each(|(t, f)| t.set(f.get()));
    }
}

/// Fill rectangles of a size with one value, which is written in `format`.
pub fn clear(memory: Memory, layout: &Layout, number: u32, format: u32, value: [u32; 4], part: Option<Part>) -> bool {
    let Some((level, _)) = layout.sub(number) else { return false };
    let mut texel = [0; 16];
    let size = format::size(format);
    format::write(format, value, &mut texel);
    let Some(rows) = layout.rows(&level, part.unwrap_or(layout.whole(&level))) else { return false };
    for (at, count) in rows {
        let cells = memory.get(at..at + count).unwrap_or_default();
        fill(cells, &texel[..size]);
    }
    true
}
fn fill(cells: &[Cell<u8>], with: &[u8]) {
    if let [one, rest @ ..] = with
        && rest.iter().all(|b| b == one)
    {
        return cells.iter().for_each(|c| c.set(*one));
    }
    cells.chunks_exact(with.len()).for_each(|to| to.iter().zip(with).for_each(|(t, b)| t.set(*b)));
}
/// Clear the depth, the stencil, or both.
pub fn clear_depth(memory: Memory, layout: &Layout, number: u32, format: u32, depth: Option<f32>, stencil: Option<u8>) -> bool {
    let Some((level, _)) = layout.sub(number) else { return false };
    let size = format::size(format);
    let Some(cells) = memory.get(level.at..level.at + level.slice) else { return false };
    let depth = depth.map(|d| if d.is_nan() { 0.0 } else { d.clamp(0.0, 1.0) });
    for cells in cells.chunks_exact(size) {
        let mut bytes = [0; 8];
        bytes.iter_mut().zip(cells).for_each(|(b, c)| *b = c.get());
        format::write_depth(format, depth, stencil, &mut bytes);
        cells.iter().zip(bytes).for_each(|(c, b)| c.set(b));
    }
    true
}

/// Make each smaller size of these from the one before: every texel is what
/// lies under it, evenly.
pub fn shrink(memory: Memory, layout: &Layout, format: u32, levels: core::ops::Range<u32>, layers: core::ops::Range<u32>, tables: &Tables) {
    if format::seen(format) != Seen::Float || format::block(format) != 1 {
        return;
    }
    let size = format::size(format);
    let count = layout.levels.len() as u32;
    let read = |at: usize| {
        let mut bytes = [0; 16];
        bytes.iter_mut().zip(memory.get(at..at + size).unwrap_or_default()).for_each(|(b, c)| *b = c.get());
        format::read(format, &bytes[..size.max(4)], tables).map(f32::from_bits)
    };
    for layer in layers {
        for n in levels.clone().skip(1) {
            let (Some((from, _)), Some((to, _))) = (layout.sub(layer * count + n - 1), layout.sub(layer * count + n)) else { continue };
            // Two texels of a side that is two long or more, with a third part
            // where its length is odd.
            let part = |n: u32, long: u32, to: u32| -> [(u32, f32); 3] {
                if long == 1 {
                    [(0, 1.0), (0, 0.0), (0, 0.0)]
                } else if long.is_multiple_of(2) {
                    [(2 * n, 0.5), (2 * n + 1, 0.5), (0, 0.0)]
                } else {
                    let all = long as f32;
                    [(2 * n, (to - n) as f32 / all), (2 * n + 1, to as f32 / all), (2 * n + 2, (n + 1) as f32 / all)]
                }
            };
            for z in 0..to.depth {
                for y in 0..to.height {
                    for x in 0..to.width {
                        let mut sum = [0.0f32; 4];
                        for (fz, a) in part(z, from.depth, to.depth) {
                            for (fy, b) in part(y, from.height, to.height) {
                                for (fx, c) in part(x, from.width, to.width) {
                                    let much = a * b * c;
                                    if much != 0.0 {
                                        let texel = read(from.at + fz as usize * from.slice + fy as usize * from.row + fx as usize * size);
                                        sum.iter_mut().zip(texel).for_each(|(s, t)| *s += t * much);
                                    }
                                }
                            }
                        }
                        let mut bytes = [0; 16];
                        format::write(format, sum.map(f32::to_bits), &mut bytes);
                        let at = to.at + z as usize * to.slice + y as usize * to.row + x as usize * size;
                        if let Some(cells) = memory.get(at..at + size) {
                            cells.iter().zip(bytes).for_each(|(c, b)| c.set(b));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    fn cells(bytes: &mut [u8]) -> &[Cell<u8>] {
        Cell::from_mut(bytes).as_slice_of_cells()
    }

    #[test]
    fn sizes_lie_one_after_the_other() {
        let layout = Layout::new(28, [8, 4, 1], 0, 2).unwrap();
        assert_eq!(layout.levels.iter().map(|l| (l.at, l.width, l.height, l.row)).collect::<Vec<_>>(), [(0, 8, 4, 32), (128, 4, 2, 16), (160, 2, 1, 8), (176, 1, 1, 4)]);
        assert_eq!((layout.layer, layout.size()), (192, 384));
        assert_eq!(layout.sub(5).map(|s| (s.0.at, s.1)), Some((192 + 128, 1)));
        assert_eq!(layout.sub(8), None);
        // BC1: whole blocks, however small.
        let blocks = Layout::new(71, [6, 6, 1], 0, 1).unwrap();
        assert_eq!(blocks.levels.iter().map(|l| (l.row, l.slice)).collect::<Vec<_>>(), [(16, 32), (8, 8), (8, 8)]);
        assert!(Layout::new(28, [8, 4, 1], 5, 1).is_none() && Layout::new(28, [0, 4, 1], 1, 1).is_none() && Layout::new(0, [4, 4, 1], 1, 1).is_none());
        assert!(Layout::new(2, [16384, 16384, 1], 1, 1).is_none() && Layout::new(2, [u32::MAX; 3], 1, u32::MAX).is_none());
    }

    #[test]
    fn parts_are_copied_and_no_others() {
        let layout = Layout::new(61, [8, 8, 1], 1, 1).unwrap();
        let own: Vec<u8> = (0..64).collect();
        let (mut a, mut b) = (vec![0; 64], vec![0; 64]);
        let (a, b) = (cells(&mut a), cells(&mut b));
        assert!(update(a, &layout, 0, None, 8, 0, |at, count| &own[at..at + count]));
        assert_eq!(a[63].get(), 63);
        let part = Part { from: [2, 3, 0], to: [5, 5, 1] };
        assert!(copy((b, &layout, 0), [4, 6, 0], (a, &layout, 0), Some(part)));
        assert_eq!(b.iter().filter(|c| c.get() != 0).map(Cell::get).collect::<Vec<_>>(), [26, 27, 28, 34, 35, 36]);
        assert_eq!(b[6 * 8 + 4].get(), 26);
        assert!(!copy((b, &layout, 0), [6, 6, 0], (a, &layout, 0), Some(part)));
        assert!(!update(a, &layout, 0, Some(Part { from: [0; 3], to: [9, 1, 1] }), 8, 0, |at, count| &own[at..at + count]));
        assert!(clear(a, &layout, 0, 61, [1.0f32.to_bits(); 4], Some(Part { from: [1, 1, 0], to: [2, 2, 1] })));
        assert_eq!((a[8].get(), a[9].get(), a[10].get()), (8, 255, 10));
        // A block goes where a texel of 64 bits is.
        let (blocks, wide) = (Layout::new(71, [8, 8, 1], 1, 1).unwrap(), Layout::new(11, [2, 2, 1], 1, 1).unwrap());
        let (mut c, mut d) = ((0..32).collect::<Vec<u8>>(), vec![0; 32]);
        let (c, d) = (cells(&mut c), cells(&mut d));
        assert!(copy((d, &wide, 0), [1, 0, 0], (c, &blocks, 0), Some(Part { from: [4, 4, 0], to: [8, 8, 1] })));
        assert_eq!(d[8].get(), 24);
        assert!(copy((c, &blocks, 0), [0, 0, 0], (d, &wide, 0), Some(Part { from: [1, 0, 0], to: [2, 1, 1] })));
        assert_eq!(c[0].get(), 24);
        copy_bytes(a, 1, a, 0, 8);
        assert_eq!(a[1..9].iter().map(Cell::get).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn smaller_sizes_keep_the_mean() {
        let tables = Tables::default();
        let layout = Layout::new(41, [5, 2, 1], 0, 1).unwrap();
        let mut memory = vec![0; layout.size()];
        for (n, v) in [1.0f32, 2.0, 3.0, 4.0, 5.0, 3.0, 4.0, 5.0, 6.0, 7.0].into_iter().enumerate() {
            memory[n * 4..n * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        let memory = cells(&mut memory);
        shrink(memory, &layout, 41, 0..3, 0..1, &tables);
        let at = |at: usize| f32::from_le_bytes(core::array::from_fn(|n| memory[at + n].get()));
        let last = layout.levels[2].at;
        assert!((at(last) - 4.0).abs() < 1e-5, "{}", at(last));
        assert!(at(layout.levels[1].at) < at(layout.levels[1].at + 4));
    }

    #[test]
    fn depth_and_stencil_apart() {
        let layout = Layout::new(45, [2, 1, 1], 1, 1).unwrap();
        let mut memory = vec![0; layout.size()];
        let memory = cells(&mut memory);
        clear_depth(memory, &layout, 0, 45, Some(1.0), None);
        clear_depth(memory, &layout, 0, 45, None, Some(7));
        assert_eq!(memory[..8].iter().map(Cell::get).collect::<Vec<_>>(), [255, 255, 255, 7, 255, 255, 255, 7]);
    }
}
