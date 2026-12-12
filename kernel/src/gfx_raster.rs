//! WolfGFX software reference rasterizer.
//!
//! The reference that a future WolfGPU backend will be compared against:
//! a bounded, allocation-free triangle rasterizer that runs on the CPU. It is
//! NOT a GPU driver and submits nothing to hardware.
//!
//! - Vertices are fixed point: `SUBPIXEL_BITS` fractional bits in x and y,
//!   within ±`MAX_PIXELS` pixels. Coverage is decided with exact integer edge
//!   functions sampled at pixel centres, so the result never depends on
//!   floating point and is the same on every CPU.
//! - Ties use the top-left rule: a centre exactly on an edge belongs to the
//!   triangle only when that edge is a top or a left edge. Two triangles
//!   that share an edge therefore never both cover, and never both miss, a
//!   pixel on it.
//! - Colour (four 8-bit channels) and 16-bit depth are interpolated with
//!   exact barycentric weights and rounded to nearest.
//! - Depth test, depth write, winding cull and a scissor rectangle.
//! - Everything is validated before the first pixel is written: a rejected
//!   draw leaves both buffers unchanged.
#![cfg_attr(not(test), allow(dead_code))]

/// Fractional bits of a vertex coordinate (1/16 pixel).
pub const SUBPIXEL_BITS: u32 = 4;
const ONE: i64 = 1 << SUBPIXEL_BITS;
const HALF: i64 = ONE / 2;
/// Largest surface edge and largest vertex distance from the origin, in
/// pixels. Keeps every edge product inside i64 with room to spare.
pub const MAX_PIXELS: u32 = 1 << 14;
const MAX_COORD: i32 = (MAX_PIXELS as i32) << SUBPIXEL_BITS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vertex {
    /// Fixed point, `SUBPIXEL_BITS` fractional bits.
    pub x: i32,
    pub y: i32,
    /// 0 is nearest.
    pub z: u16,
    /// 0xAARRGGBB; every channel is interpolated.
    pub color: u32,
}

impl Vertex {
    /// Vertex at a whole-pixel corner position (not a pixel centre).
    pub const fn at(x: i32, y: i32, z: u16, color: u32) -> Self {
        Self {
            x: x << SUBPIXEL_BITS,
            y: y << SUBPIXEL_BITS,
            z,
            color,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cull {
    None,
    /// Discard triangles that run clockwise on screen (y grows downwards).
    Clockwise,
    CounterClockwise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthTest {
    Off,
    Less { write: bool },
    LessEqual { write: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub scissor: Rect,
    pub cull: Cull,
    pub depth: DepthTest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSurface,
    ShortColor,
    ShortDepth,
    MissingDepth,
    ScissorOutside,
    CoordinateRange,
    IndexRange,
}

/// Pixels whose centre a draw covered, and pixels it wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub covered: u64,
    pub written: u64,
}

pub struct Surface<'a> {
    pub width: u32,
    pub height: u32,
    /// Row stride, in pixels, of both buffers.
    pub pitch: u32,
    pub color: &'a mut [u32],
    pub depth: Option<&'a mut [u16]>,
}

impl Surface<'_> {
    fn check(&self, state: &State) -> Result<(), Error> {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_PIXELS
            || self.height > MAX_PIXELS
            || self.pitch < self.width
        {
            return Err(Error::InvalidSurface);
        }
        let needed = (self.pitch as usize)
            .checked_mul(self.height as usize - 1)
            .and_then(|rows| rows.checked_add(self.width as usize))
            .ok_or(Error::InvalidSurface)?;
        if self.color.len() < needed {
            return Err(Error::ShortColor);
        }
        match (&self.depth, state.depth) {
            (Some(depth), _) if depth.len() < needed => return Err(Error::ShortDepth),
            (None, DepthTest::Less { .. } | DepthTest::LessEqual { .. }) => {
                return Err(Error::MissingDepth);
            }
            _ => {}
        }
        let scissor = state.scissor;
        let inside = scissor
            .x
            .checked_add(scissor.width)
            .is_some_and(|right| right <= self.width)
            && scissor
                .y
                .checked_add(scissor.height)
                .is_some_and(|bottom| bottom <= self.height);
        if !inside {
            return Err(Error::ScissorOutside);
        }
        Ok(())
    }
}

/// One covered pixel, before any depth test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub x: u32,
    pub y: u32,
    pub z: u16,
    pub color: u32,
}

fn in_range(v: &Vertex) -> bool {
    (-MAX_COORD..=MAX_COORD).contains(&v.x) && (-MAX_COORD..=MAX_COORD).contains(&v.y)
}

/// Twice the signed area of `a b p`, in 1/256 pixel² units. Positive when
/// the three run clockwise on screen.
fn edge(a: &Vertex, b: &Vertex, px: i64, py: i64) -> i64 {
    (b.x as i64 - a.x as i64) * (py - a.y as i64) - (b.y as i64 - a.y as i64) * (px - a.x as i64)
}

/// With the triangle ordered clockwise on screen, a top edge runs right
/// along a row and a left edge runs upwards.
fn top_left(a: &Vertex, b: &Vertex) -> bool {
    (a.y == b.y && b.x > a.x) || b.y < a.y
}

fn lerp(weights: [i64; 3], area: i64, values: [i64; 3]) -> i64 {
    let sum = weights[0] * values[0] + weights[1] * values[1] + weights[2] * values[2];
    (sum + area / 2) / area
}

fn channel(color: u32, shift: u32) -> i64 {
    ((color >> shift) & 0xff) as i64
}

/// Visit every pixel of `triangle` inside `scissor`, in row order. The
/// caller has already checked that the scissor and vertices are in range.
fn visit(triangle: &[Vertex; 3], scissor: Rect, cull: Cull, mut f: impl FnMut(Fragment)) {
    let [mut a, mut b, c] = *triangle;
    let mut area = edge(&a, &b, c.x as i64, c.y as i64);
    match cull {
        Cull::Clockwise if area > 0 => return,
        Cull::CounterClockwise if area < 0 => return,
        _ => {}
    }
    if area == 0 || scissor.width == 0 || scissor.height == 0 {
        return;
    }
    if area < 0 {
        core::mem::swap(&mut a, &mut b);
        area = -area;
    }
    let v = [a, b, c];
    // Edge k is opposite vertex k, so its value is vertex k's weight.
    let edges = [(1, 2), (2, 0), (0, 1)];
    let bias: [i64; 3] = edges.map(|(from, to)| if top_left(&v[from], &v[to]) { 0 } else { 1 });

    let min = |p: fn(&Vertex) -> i32| v.iter().map(p).min().unwrap() as i64;
    let max = |p: fn(&Vertex) -> i32| v.iter().map(p).max().unwrap() as i64;
    // Pixel columns whose centre (x * ONE + HALF) lies in [min_x, max_x].
    let first = |lo: i64| (lo - HALF + ONE - 1).div_euclid(ONE);
    let last = |hi: i64| (hi - HALF).div_euclid(ONE);
    let x0 = first(min(|p| p.x)).max(scissor.x as i64);
    let x1 = last(max(|p| p.x)).min(scissor.x as i64 + scissor.width as i64 - 1);
    let y0 = first(min(|p| p.y)).max(scissor.y as i64);
    let y1 = last(max(|p| p.y)).min(scissor.y as i64 + scissor.height as i64 - 1);
    if x0 > x1 || y0 > y1 {
        return;
    }

    let depth = [a.z, b.z, c.z].map(i64::from);
    let channels = [24, 16, 8, 0].map(|shift| v.map(|p| channel(p.color, shift)));
    for y in y0..=y1 {
        let py = y * ONE + HALF;
        for x in x0..=x1 {
            let px = x * ONE + HALF;
            let weights = edges.map(|(from, to)| edge(&v[from], &v[to], px, py));
            if (0..3).any(|k| weights[k] < bias[k]) {
                continue;
            }
            let mut color = 0u32;
            for (index, values) in channels.iter().enumerate() {
                color |= (lerp(weights, area, *values) as u32) << (24 - 8 * index);
            }
            f(Fragment {
                x: x as u32,
                y: y as u32,
                z: lerp(weights, area, depth) as u16,
                color,
            });
        }
    }
}

/// Every pixel of one triangle, with interpolated depth and colour, before
/// any depth test. For callers that do their own blending, and for tests.
pub fn fragments(
    width: u32,
    height: u32,
    scissor: Rect,
    cull: Cull,
    triangle: &[Vertex; 3],
    f: impl FnMut(Fragment),
) -> Result<(), Error> {
    let mut none: [u32; 0] = [];
    let surface = Surface {
        width,
        height,
        pitch: width,
        color: &mut none,
        depth: None,
    };
    let state = State {
        scissor,
        cull,
        depth: DepthTest::Off,
    };
    match surface.check(&state) {
        Ok(()) | Err(Error::ShortColor) => {}
        Err(error) => return Err(error),
    }
    if !triangle.iter().all(in_range) {
        return Err(Error::CoordinateRange);
    }
    visit(triangle, scissor, cull, f);
    Ok(())
}

/// Draw indexed triangles. Every index and vertex is checked before the
/// first write, so a rejected mesh changes nothing.
pub fn draw(
    surface: &mut Surface<'_>,
    state: &State,
    vertices: &[Vertex],
    triangles: &[[u16; 3]],
) -> Result<Stats, Error> {
    surface.check(state)?;
    for triangle in triangles {
        for &index in triangle {
            let vertex = vertices.get(index as usize).ok_or(Error::IndexRange)?;
            if !in_range(vertex) {
                return Err(Error::CoordinateRange);
            }
        }
    }
    let mut stats = Stats::default();
    let pitch = surface.pitch as usize;
    for triangle in triangles {
        let corners = triangle.map(|index| vertices[index as usize]);
        visit(&corners, state.scissor, state.cull, |fragment| {
            stats.covered += 1;
            let at = fragment.y as usize * pitch + fragment.x as usize;
            let (pass, write) = match (state.depth, surface.depth.as_deref()) {
                (DepthTest::Off, _) => (true, false),
                (DepthTest::Less { write }, Some(depth)) => (fragment.z < depth[at], write),
                (DepthTest::LessEqual { write }, Some(depth)) => (fragment.z <= depth[at], write),
                // Checked before drawing.
                (_, None) => (false, false),
            };
            if !pass {
                return;
            }
            if write {
                if let Some(depth) = surface.depth.as_deref_mut() {
                    depth[at] = fragment.z;
                }
            }
            surface.color[at] = fragment.color;
            stats.written += 1;
        })
    }
    Ok(stats)
}

/// A fixed scene used as cross-platform evidence: the host tests and the
/// emulator smoke both render it and must both produce these checksums.
pub mod scene {
    use super::{Cull, DepthTest, Error, Rect, State, Stats, Surface, Vertex};

    pub const WIDTH: u32 = 256;
    pub const HEIGHT: u32 = 160;
    pub const PIXELS: usize = (WIDTH * HEIGHT) as usize;
    pub const CLEAR_COLOR: u32 = 0xff10_1820;
    /// FNV-1a 64 of the colour buffer: row-major, little-endian pixels.
    pub const COLOR_FNV: u64 = 0x73f2_d32d_4391_e05c;
    /// FNV-1a 64 of the depth buffer: row-major, little-endian values.
    pub const DEPTH_FNV: u64 = 0x0cab_2ba4_4925_c7fd;
    pub const COVERED: u64 = 31_884;
    pub const WRITTEN: u64 = 26_596;

    /// Coordinates in 1/16 pixel, deliberately off the pixel grid.
    const fn v(x: i32, y: i32, z: u16, color: u32) -> Vertex {
        Vertex { x, y, z, color }
    }

    pub const VERTICES: [Vertex; 12] = [
        // Gouraud triangle sloping away from the viewer.
        v(83, 77, 1_000, 0xffff_2010),
        v(3_901, 403, 40_000, 0xff10_ff30),
        v(1_237, 2_461, 20_000, 0xff20_40ff),
        // Crosses the first in depth, so where they meet comes from
        // interpolated depth, not from draw order.
        v(331, 2_203, 2_000, 0xfff0_e040),
        v(3_777, 2_350, 30_000, 0xff80_30c0),
        v(2_500, 150, 45_000, 0xfff0_f0f0),
        // Thin sliver, a few pixels high.
        v(200, 1_300, 500, 0xff00_ffff),
        v(4_000, 1_340, 500, 0xff00_ffff),
        v(4_010, 1_395, 500, 0xffff_00ff),
        // Counter-clockwise on screen: removed by the second pass's cull.
        v(1_600, 300, 100, 0xffff_ffff),
        v(1_500, 1_800, 100, 0xffff_ffff),
        v(3_000, 1_000, 100, 0xffff_ffff),
    ];

    const PASSES: [(State, &[[u16; 3]]); 2] = [
        (
            State {
                scissor: Rect {
                    x: 0,
                    y: 0,
                    width: WIDTH,
                    height: HEIGHT,
                },
                cull: Cull::None,
                depth: DepthTest::Less { write: true },
            },
            &[[0, 1, 2], [3, 4, 5]],
        ),
        (
            State {
                scissor: Rect {
                    x: 8,
                    y: 8,
                    width: WIDTH - 16,
                    height: HEIGHT - 16,
                },
                cull: Cull::CounterClockwise,
                depth: DepthTest::LessEqual { write: false },
            },
            &[[6, 7, 8], [9, 10, 11]],
        ),
    ];

    /// Clear `color` and `depth` (each at least `PIXELS` long, pitch
    /// `WIDTH`) and draw the scene.
    pub fn render(color: &mut [u32], depth: &mut [u16]) -> Result<Stats, Error> {
        if color.len() < PIXELS {
            return Err(Error::ShortColor);
        }
        if depth.len() < PIXELS {
            return Err(Error::ShortDepth);
        }
        color[..PIXELS].fill(CLEAR_COLOR);
        depth[..PIXELS].fill(u16::MAX);
        let mut surface = Surface {
            width: WIDTH,
            height: HEIGHT,
            pitch: WIDTH,
            color,
            depth: Some(depth),
        };
        let mut total = Stats::default();
        for (state, triangles) in PASSES {
            let stats = super::draw(&mut surface, &state, &VERTICES, triangles)?;
            total.covered += stats.covered;
            total.written += stats.written;
        }
        Ok(total)
    }

    /// FNV-1a 64 over little-endian words, fed one at a time.
    #[derive(Clone, Copy)]
    pub struct Fnv(pub u64);

    impl Fnv {
        pub const fn new() -> Self {
            Self(0xcbf2_9ce4_8422_2325)
        }
        pub fn bytes(&mut self, bytes: &[u8]) {
            for &byte in bytes {
                self.0 = (self.0 ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }

    pub fn color_fnv(color: &[u32]) -> u64 {
        let mut hash = Fnv::new();
        color
            .iter()
            .for_each(|pixel| hash.bytes(&pixel.to_le_bytes()));
        hash.0
    }

    pub fn depth_fnv(depth: &[u16]) -> u64 {
        let mut hash = Fnv::new();
        depth.iter().for_each(|z| hash.bytes(&z.to_le_bytes()));
        hash.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 32;
    const H: u32 = 24;
    const FULL: Rect = Rect {
        x: 0,
        y: 0,
        width: W,
        height: H,
    };

    fn state(depth: DepthTest) -> State {
        State {
            scissor: FULL,
            cull: Cull::None,
            depth,
        }
    }

    /// Exact point-in-triangle with the top-left rule, written separately
    /// from `visit` in i128 over the whole surface.
    fn reference(t: &[Vertex; 3], x: u32, y: u32) -> bool {
        let p = (
            (x as i128) * ONE as i128 + HALF as i128,
            (y as i128) * ONE as i128 + HALF as i128,
        );
        let v: [(i128, i128); 3] = t.map(|q| (q.x as i128, q.y as i128));
        let cross = |a: (i128, i128), b: (i128, i128), c: (i128, i128)| {
            (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
        };
        let area = cross(v[0], v[1], v[2]);
        if area == 0 {
            return false;
        }
        let order = if area > 0 { [0, 1, 2] } else { [1, 0, 2] };
        let v = order.map(|i| v[i]);
        (0..3).all(|k| {
            let (a, b) = (v[(k + 1) % 3], v[(k + 2) % 3]);
            let e = cross(a, b, p);
            let top = a.1 == b.1 && b.0 > a.0;
            let left = b.1 < a.1;
            e > 0 || (e == 0 && (top || left))
        })
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn range(&mut self, lo: i32, hi: i32) -> i32 {
            lo + (self.next() % (hi - lo + 1) as u64) as i32
        }
    }

    fn coverage(t: &[Vertex; 3], scissor: Rect) -> [[u8; W as usize]; H as usize] {
        let mut hits = [[0u8; W as usize]; H as usize];
        fragments(W, H, scissor, Cull::None, t, |f| {
            hits[f.y as usize][f.x as usize] += 1
        })
        .unwrap();
        hits
    }

    #[test]
    fn coverage_matches_an_exact_reference_for_random_triangles() {
        let mut rng = Rng(0x5eed_0f_1a57);
        let lo = -4 << SUBPIXEL_BITS;
        for _ in 0..3000 {
            let t = [0, 1, 2].map(|_| Vertex {
                x: rng.range(lo, ((W as i32) + 4) << SUBPIXEL_BITS),
                y: rng.range(lo, ((H as i32) + 4) << SUBPIXEL_BITS),
                z: 0,
                color: 0,
            });
            let hits = coverage(&t, FULL);
            for y in 0..H {
                for x in 0..W {
                    assert_eq!(hits[y as usize][x as usize] == 1, reference(&t, x, y));
                    assert!(hits[y as usize][x as usize] <= 1);
                }
            }
        }
    }

    #[test]
    fn edges_on_pixel_centres_follow_the_top_left_rule() {
        // A square from centre (1,1) to centre (5,4), split on its diagonal.
        let c = |x: i32, y: i32| Vertex {
            x: (x << SUBPIXEL_BITS) + HALF as i32,
            y: (y << SUBPIXEL_BITS) + HALF as i32,
            z: 0,
            color: 0,
        };
        let (tl, tr, br, bl) = (c(1, 1), c(5, 1), c(5, 4), c(1, 4));
        let mut total = [[0u8; W as usize]; H as usize];
        for t in [[tl, tr, br], [tl, br, bl]] {
            let hits = coverage(&t, FULL);
            for y in 0..H as usize {
                for x in 0..W as usize {
                    total[y][x] += hits[y][x];
                }
            }
        }
        for y in 0..H as usize {
            for x in 0..W as usize {
                // Left and top edges in, right and bottom edges out.
                let inside = (1..5).contains(&x) && (1..4).contains(&y);
                assert_eq!(total[y][x], inside as u8, "pixel {x},{y}");
            }
        }
    }

    #[test]
    fn a_mesh_with_shared_edges_covers_every_pixel_exactly_once() {
        // A 5x4 grid of jittered vertices spanning beyond the surface; every
        // cell split into two triangles, alternating diagonals.
        let mut rng = Rng(0xfeed_beef);
        for _ in 0..200 {
            let (cols, rows) = (6usize, 5usize);
            let mut vertices = [Vertex::at(0, 0, 0, 0); 30];
            for row in 0..rows {
                for col in 0..cols {
                    let edge_x = col == 0 || col == cols - 1;
                    let edge_y = row == 0 || row == rows - 1;
                    let base_x = (col as i32 * 8 - 4) << SUBPIXEL_BITS;
                    let base_y = (row as i32 * 7 - 2) << SUBPIXEL_BITS;
                    let jitter = 24; // 1.5 px: never folds a cell
                    vertices[row * cols + col] = Vertex {
                        x: base_x
                            + if edge_x {
                                0
                            } else {
                                rng.range(-jitter, jitter)
                            },
                        y: base_y
                            + if edge_y {
                                0
                            } else {
                                rng.range(-jitter, jitter)
                            },
                        z: 0,
                        color: 0,
                    };
                }
            }
            let mut total = [[0u8; W as usize]; H as usize];
            for row in 0..rows - 1 {
                for col in 0..cols - 1 {
                    let i = |r: usize, c: usize| vertices[r * cols + c];
                    let (a, b, c, d) = (
                        i(row, col),
                        i(row, col + 1),
                        i(row + 1, col + 1),
                        i(row + 1, col),
                    );
                    let halves = if (row + col) % 2 == 0 {
                        [[a, b, c], [a, c, d]]
                    } else {
                        [[a, b, d], [b, c, d]]
                    };
                    for t in halves {
                        let hits = coverage(&t, FULL);
                        for y in 0..H as usize {
                            for x in 0..W as usize {
                                total[y][x] += hits[y][x];
                            }
                        }
                    }
                }
            }
            assert!(total.iter().flatten().all(|&n| n == 1));
        }
    }

    #[test]
    fn colour_and_depth_are_exact_at_vertices_and_constant_when_flat() {
        let t = [
            Vertex {
                x: (2 << SUBPIXEL_BITS) + 8,
                y: (2 << SUBPIXEL_BITS) + 8,
                z: 100,
                color: 0xff10_2030,
            },
            Vertex {
                x: (20 << SUBPIXEL_BITS) + 8,
                y: (2 << SUBPIXEL_BITS) + 8,
                z: 900,
                color: 0x80f0_e0d0,
            },
            Vertex {
                x: (2 << SUBPIXEL_BITS) + 8,
                y: (20 << SUBPIXEL_BITS) + 8,
                z: 500,
                color: 0x0000_ff00,
            },
        ];
        let mut seen = 0;
        fragments(W, H, FULL, Cull::None, &t, |f| {
            if (f.x, f.y) == (2, 2) {
                assert_eq!((f.z, f.color), (100, 0xff10_2030));
                seen += 1;
            }
            // Halfway along the top edge.
            if (f.x, f.y) == (11, 2) {
                assert_eq!(f.z, 500);
                assert_eq!(f.color, 0xc080_8080);
                seen += 1;
            }
        })
        .unwrap();
        assert_eq!(seen, 2);

        let flat = t.map(|v| Vertex {
            z: 7,
            color: 0x1234_5678,
            ..v
        });
        let mut count = 0;
        fragments(W, H, FULL, Cull::None, &flat, |f| {
            assert_eq!((f.z, f.color), (7, 0x1234_5678));
            count += 1;
        })
        .unwrap();
        assert!(count > 100);
    }

    #[test]
    fn the_nearer_triangle_wins_in_either_order() {
        let near = [
            Vertex::at(0, 0, 10, 0xff00_00ff),
            Vertex::at(W as i32, 0, 10, 0xff00_00ff),
            Vertex::at(0, H as i32, 10, 0xff00_00ff),
        ];
        let far = [
            Vertex::at(0, 0, 20, 0xffff_0000),
            Vertex::at(W as i32, 0, 20, 0xffff_0000),
            Vertex::at(W as i32, H as i32, 20, 0xffff_0000),
        ];
        let draw_both = |first: [Vertex; 3], second: [Vertex; 3]| {
            let mut color = [0u32; (W * H) as usize];
            let mut depth = [u16::MAX; (W * H) as usize];
            let mut surface = Surface {
                width: W,
                height: H,
                pitch: W,
                color: &mut color,
                depth: Some(&mut depth),
            };
            let mut vertices = [Vertex::at(0, 0, 0, 0); 6];
            vertices[..3].copy_from_slice(&first);
            vertices[3..].copy_from_slice(&second);
            draw(
                &mut surface,
                &state(DepthTest::Less { write: true }),
                &vertices,
                &[[0, 1, 2], [3, 4, 5]],
            )
            .unwrap();
            color
        };
        let a = draw_both(near, far);
        let b = draw_both(far, near);
        assert_eq!(a, b);
        assert!(a.contains(&0xff00_00ff) && a.contains(&0xffff_0000));
        // A pixel both cover shows the near one.
        assert_eq!(a[(2 * W + 20) as usize], 0xff00_00ff);
    }

    #[test]
    fn depth_without_write_tests_but_keeps_the_buffer() {
        let t = [
            Vertex::at(0, 0, 5, 1),
            Vertex::at(W as i32, 0, 5, 1),
            Vertex::at(0, H as i32, 5, 1),
        ];
        let mut color = [0u32; (W * H) as usize];
        let mut depth = [5u16; (W * H) as usize];
        let mut surface = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut color,
            depth: Some(&mut depth),
        };
        let less = draw(
            &mut surface,
            &state(DepthTest::Less { write: false }),
            &t,
            &[[0, 1, 2]],
        )
        .unwrap();
        assert_eq!(less.written, 0);
        assert!(less.covered > 0);
        let equal = draw(
            &mut surface,
            &state(DepthTest::LessEqual { write: false }),
            &t,
            &[[0, 1, 2]],
        )
        .unwrap();
        assert_eq!(equal.written, less.covered);
        assert!(depth.iter().all(|&z| z == 5));
    }

    #[test]
    fn cull_discards_only_the_named_winding() {
        let clockwise = [
            Vertex::at(0, 0, 0, 1),
            Vertex::at(8, 0, 0, 1),
            Vertex::at(0, 8, 0, 1),
        ];
        let counter = [clockwise[0], clockwise[2], clockwise[1]];
        let count = |t: &[Vertex; 3], cull| {
            let mut n = 0;
            fragments(W, H, FULL, cull, t, |_| n += 1).unwrap();
            n
        };
        assert_eq!(count(&clockwise, Cull::None), count(&counter, Cull::None));
        assert_eq!(count(&clockwise, Cull::Clockwise), 0);
        assert!(count(&clockwise, Cull::CounterClockwise) > 0);
        assert_eq!(count(&counter, Cull::CounterClockwise), 0);
        assert!(count(&counter, Cull::Clockwise) > 0);
        let line = [
            Vertex::at(0, 0, 0, 1),
            Vertex::at(4, 4, 0, 1),
            Vertex::at(8, 8, 0, 1),
        ];
        assert_eq!(count(&line, Cull::None), 0);
    }

    #[test]
    fn the_scissor_clips_without_changing_what_is_inside() {
        let t = [
            Vertex::at(-10, -10, 0, 1),
            Vertex::at(60, -10, 0, 1),
            Vertex::at(-10, 60, 0, 1),
        ];
        let scissor = Rect {
            x: 3,
            y: 4,
            width: 10,
            height: 6,
        };
        let clipped = coverage(&t, scissor);
        let whole = coverage(&t, FULL);
        for y in 0..H {
            for x in 0..W {
                let inside = (3..13).contains(&x) && (4..10).contains(&y);
                let expect = if inside {
                    whole[y as usize][x as usize]
                } else {
                    0
                };
                assert_eq!(clipped[y as usize][x as usize], expect);
            }
        }
        let empty = Rect {
            width: 0,
            ..scissor
        };
        assert!(coverage(&t, empty).iter().flatten().all(|&n| n == 0));
    }

    #[test]
    fn a_rejected_draw_writes_nothing() {
        let mut color = [0xdead_beefu32; (W * H) as usize];
        let mut depth = [9u16; (W * H) as usize];
        let good = Vertex::at(1, 1, 0, 1);
        let vertices = [
            good,
            Vertex::at(30, 1, 0, 1),
            Vertex::at(1, 20, 0, 1),
            Vertex {
                x: MAX_COORD + 1,
                ..good
            },
        ];
        let mut surface = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut color,
            depth: Some(&mut depth),
        };
        let on = state(DepthTest::LessEqual { write: true });
        // The first triangle is fine; the mesh is still refused whole.
        assert_eq!(
            draw(&mut surface, &on, &vertices, &[[0, 1, 2], [0, 1, 3]]),
            Err(Error::CoordinateRange)
        );
        assert_eq!(
            draw(&mut surface, &on, &vertices, &[[0, 1, 2], [0, 1, 4]]),
            Err(Error::IndexRange)
        );
        let outside = State {
            scissor: Rect {
                x: 30,
                y: 0,
                width: 3,
                height: 1,
            },
            ..on
        };
        assert_eq!(
            draw(&mut surface, &outside, &vertices, &[[0, 1, 2]]),
            Err(Error::ScissorOutside)
        );
        surface.pitch = W - 1;
        assert_eq!(
            draw(&mut surface, &on, &vertices, &[[0, 1, 2]]),
            Err(Error::InvalidSurface)
        );
        surface.pitch = W + 1;
        assert_eq!(
            draw(&mut surface, &on, &vertices, &[[0, 1, 2]]),
            Err(Error::ShortColor)
        );
        surface.depth = None;
        surface.pitch = W;
        assert_eq!(
            draw(&mut surface, &on, &vertices, &[[0, 1, 2]]),
            Err(Error::MissingDepth)
        );
        drop(surface);
        assert!(color.iter().all(|&c| c == 0xdead_beef));
        assert!(depth.iter().all(|&z| z == 9));
    }

    #[test]
    fn short_depth_and_pitch_padding_are_checked() {
        let mut color = [0u32; 40 * 3];
        let mut short = [u16::MAX; 40 * 2 + 7];
        let mut depth = [u16::MAX; 40 * 2 + 8];
        let t = [
            Vertex::at(0, 0, 0, 7),
            Vertex::at(8, 0, 0, 7),
            Vertex::at(0, 3, 0, 7),
        ];
        let st = State {
            scissor: Rect {
                x: 0,
                y: 0,
                width: 8,
                height: 3,
            },
            cull: Cull::None,
            depth: DepthTest::Less { write: true },
        };
        let mut surface = Surface {
            width: 8,
            height: 3,
            pitch: 40,
            color: &mut color,
            depth: Some(&mut short),
        };
        assert_eq!(
            draw(&mut surface, &st, &t, &[[0, 1, 2]]),
            Err(Error::ShortDepth)
        );
        surface.depth = Some(&mut depth);
        let stats = draw(&mut surface, &st, &t, &[[0, 1, 2]]).unwrap();
        assert_eq!(stats.covered, stats.written);
        // Padding columns past the width are never touched.
        for row in 0..3 {
            assert!(color[row * 40 + 8..row * 40 + 40].iter().all(|&c| c == 0));
        }
    }

    #[test]
    fn the_largest_coordinates_do_not_overflow() {
        let far = MAX_COORD;
        let t = [
            Vertex {
                x: -far,
                y: -far,
                z: 0,
                color: 0xffff_ffff,
            },
            Vertex {
                x: far,
                y: -far,
                z: u16::MAX,
                color: 0,
            },
            Vertex {
                x: 0,
                y: far,
                z: u16::MAX,
                color: 0xffff_ffff,
            },
        ];
        let hits = coverage(&t, FULL);
        for y in 0..H {
            for x in 0..W {
                assert_eq!(hits[y as usize][x as usize] == 1, reference(&t, x, y));
            }
        }
        assert!(hits.iter().flatten().all(|&n| n == 1));
    }

    #[test]
    fn fnv_matches_published_vectors() {
        let mut hash = scene::Fnv::new();
        assert_eq!(hash.0, 0xcbf2_9ce4_8422_2325);
        hash.bytes(b"a");
        assert_eq!(hash.0, 0xaf63_dc4c_8601_ec8c);
        let mut hash = scene::Fnv::new();
        hash.bytes(b"foobar");
        assert_eq!(hash.0, 0x8594_4171_f739_67e8);
    }

    #[test]
    fn the_reference_scene_has_its_published_checksums() {
        let mut color = [0u32; scene::PIXELS];
        let mut depth = [0u16; scene::PIXELS];
        let stats = scene::render(&mut color, &mut depth).unwrap();
        let (c, d) = (scene::color_fnv(&color), scene::depth_fnv(&depth));
        println!(
            "covered={} written={} color={c:#018x} depth={d:#018x}",
            stats.covered, stats.written
        );
        assert_eq!(
            (stats.covered, stats.written),
            (scene::COVERED, scene::WRITTEN)
        );
        assert_eq!((c, d), (scene::COLOR_FNV, scene::DEPTH_FNV));
        // Rendering again, over dirty buffers, gives the same image.
        color.fill(0x1234_5678);
        depth.fill(7);
        assert_eq!(scene::render(&mut color, &mut depth), Ok(stats));
        assert_eq!((scene::color_fnv(&color), scene::depth_fnv(&depth)), (c, d));
        // The clear colour shows around the triangles, and the culled
        // triangle's pure white appears nowhere.
        assert!(color.contains(&scene::CLEAR_COLOR));
        assert!(!color.contains(&0xffff_ffff));
        // The two large triangles meet along a line set by depth: where
        // both cover a pixel, each wins somewhere.
        let full = Rect {
            x: 0,
            y: 0,
            width: scene::WIDTH,
            height: scene::HEIGHT,
        };
        let tri = |i: usize| [0, 1, 2].map(|k| scene::VERTICES[3 * i + k]);
        let mut first = [None; scene::PIXELS];
        fragments(
            scene::WIDTH,
            scene::HEIGHT,
            full,
            Cull::None,
            &tri(0),
            |f| first[(f.y * scene::WIDTH + f.x) as usize] = Some(f.z),
        )
        .unwrap();
        let (mut first_wins, mut second_wins) = (0, 0);
        fragments(
            scene::WIDTH,
            scene::HEIGHT,
            full,
            Cull::None,
            &tri(1),
            |f| {
                let at = (f.y * scene::WIDTH + f.x) as usize;
                if let Some(z) = first[at] {
                    if depth[at] == z && z <= f.z {
                        first_wins += 1;
                    } else if depth[at] == f.z {
                        second_wins += 1;
                    }
                }
            },
        )
        .unwrap();
        assert!(
            first_wins > 100 && second_wins > 100,
            "{first_wins} {second_wins}"
        );
        // Without the cull, the fourth triangle would have drawn.
        let mut culled = 0;
        fragments(
            scene::WIDTH,
            scene::HEIGHT,
            full,
            Cull::None,
            &tri(3),
            |_| culled += 1,
        )
        .unwrap();
        assert!(culled > 1000);
    }

    #[test]
    fn the_reference_scene_refuses_short_buffers() {
        let mut color = [0u32; scene::PIXELS - 1];
        let mut depth = [0u16; scene::PIXELS];
        assert_eq!(
            scene::render(&mut color, &mut depth),
            Err(Error::ShortColor)
        );
        let mut color = [0u32; scene::PIXELS];
        let mut depth = [0u16; scene::PIXELS - 1];
        assert_eq!(
            scene::render(&mut color, &mut depth),
            Err(Error::ShortDepth)
        );
    }
}
