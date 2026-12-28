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

/// Fractional bits of a vertex coordinate (1/16 pixel).
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
pub const SUBPIXEL_BITS: u32 = 4;
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
const ONE: i64 = 1 << SUBPIXEL_BITS;
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
const HALF: i64 = ONE / 2;
/// Largest surface edge and largest vertex distance from the origin, in
/// pixels. Keeps every edge product inside i64 with room to spare.
#[cfg(not(wolfos_desktop))]
pub const MAX_PIXELS: u32 = 1 << 14;
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
const MAX_COORD: i32 = (MAX_PIXELS as i32) << SUBPIXEL_BITS;

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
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

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
impl Vertex {
    /// Vertex at a whole-pixel corner position (not a pixel centre).
    #[cfg(test)]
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

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cull {
    None,
    /// Discard triangles that run clockwise on screen (y grows downwards).
    /// Culling and depth testing serve 3D meshes: today the rasterizer
    /// smoke and the host tests; the compositor draws flat quads. The
    /// smoke culls counter-clockwise triangles only.
    #[cfg(test)]
    Clockwise,
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    CounterClockwise,
}

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthTest {
    /// Flat quads; the rasterizer smoke always tests depth.
    #[cfg(test)]
    Off,
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    Less { write: bool },
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    LessEqual { write: bool },
}

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub scissor: Rect,
    pub cull: Cull,
    pub depth: DepthTest,
    pub blend: Blend,
}

#[cfg(not(wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// The fragment replaces the pixel.
    Replace,
    /// Premultiplied-alpha "over": `src + dst * (255 - src_alpha) / 255`
    /// per channel, rounded to nearest. A channel that is not premultiplied
    /// (larger than its alpha) saturates at 255. Only the compositor blends.
    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
    SourceOver,
}

/// Wrap mode for texture coordinates outside the texture.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    Clamp,
    // No drawing path tiles a texture yet; the rasterizer tests do.
    #[cfg(test)]
    Repeat,
}

/// Fractional bits of a texture coordinate (1/256 texel).
#[cfg(test)]
pub const UV_BITS: u32 = 8;
/// Largest texture coordinate magnitude, in texels.
#[cfg(test)]
pub const MAX_TEXELS: u32 = 1 << 16;
#[cfg(test)]
const MAX_UV: i32 = (MAX_TEXELS as i32) << UV_BITS;

/// 0xAARRGGBB texels, rows packed, nearest-texel sampling.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub struct Texture<'a> {
    pub width: u32,
    pub height: u32,
    pub texels: &'a [u32],
    pub wrap: Wrap,
}

#[cfg(test)]
impl Texture<'_> {
    fn valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.width <= MAX_PIXELS
            && self.height <= MAX_PIXELS
            && self.texels.len() >= self.width as usize * self.height as usize
    }

    /// The texel whose square holds `(u, v)`, in 1/256 texel units.
    fn sample(&self, u: i64, v: i64) -> u32 {
        let pick = |t: i64, size: u32| {
            let texel = t.div_euclid(1 << UV_BITS);
            match self.wrap {
                #[cfg(test)]
                Wrap::Repeat => texel.rem_euclid(size as i64),
                Wrap::Clamp => texel.clamp(0, size as i64 - 1),
            }
        };
        let (x, y) = (pick(u, self.width), pick(v, self.height));
        self.texels[y as usize * self.width as usize + x as usize]
    }
}

/// `round(t / 255)` for `t` in `0..=255 * 255`, without a division.
#[cfg(any(
    test,
    feature = "ps2-desktop-terminal-smoke",
    feature = "qemu-stdvga-compositor-smoke",
    feature = "qemu-stdvga-desktop-terminal-smoke",
    feature = "usb-desktop-terminal-smoke",
))]
pub fn div255(t: u32) -> u32 {
    let t = t + 128;
    (t + (t >> 8)) >> 8
}

/// Multiply two colours channel by channel, as if each were in 0..=1.
#[cfg(test)]
pub fn modulate(a: u32, b: u32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        out |= div255(((a >> shift) & 0xff) * ((b >> shift) & 0xff)) << shift;
    }
    out
}

/// Premultiplied source over destination; see `Blend::SourceOver`.
#[cfg(any(
    test,
    feature = "ps2-desktop-terminal-smoke",
    feature = "qemu-stdvga-compositor-smoke",
    feature = "qemu-stdvga-desktop-terminal-smoke",
    feature = "usb-desktop-terminal-smoke",
))]
pub fn over(src: u32, dst: u32) -> u32 {
    let keep = 255 - (src >> 24);
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        let channel = ((src >> shift) & 0xff) + div255(((dst >> shift) & 0xff) * keep);
        out |= channel.min(255) << shift;
    }
    out
}

#[cfg(not(wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSurface,
    ShortColor,
    ShortDepth,
    /// A depth test without a depth buffer.
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    MissingDepth,
    ScissorOutside,
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    CoordinateRange,
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    IndexRange,
    /// An image shorter than its size, from the compositor's `blit` or a
    /// textured draw.
    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
    InvalidTexture,
    /// Fewer texture coordinates than vertices, or one out of range.
    #[cfg(test)]
    UvRange,
    /// Fewer perspective weights than vertices, or a zero one. Only the
    /// host tests draw with perspective so far.
    #[cfg(test)]
    WRange,
}

/// Pixels whose centre a draw covered, and pixels it wrote.
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub covered: u64,
    pub written: u64,
}

#[cfg(not(wolfos_desktop))]
pub struct Surface<'a> {
    pub width: u32,
    pub height: u32,
    /// Row stride, in pixels, of both buffers.
    pub pitch: u32,
    pub color: &'a mut [u32],
    pub depth: Option<&'a mut [u16]>,
}

#[cfg(not(wolfos_desktop))]
impl Surface<'_> {
    /// The buffers hold the surface.
    fn check_buffers(&self) -> Result<(), Error> {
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
        if self.depth.as_ref().is_some_and(|depth| depth.len() < needed) {
            return Err(Error::ShortDepth);
        }
        Ok(())
    }

    fn check_scissor(&self, scissor: Rect) -> Result<(), Error> {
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

    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    fn check(&self, state: &State) -> Result<(), Error> {
        self.check_buffers()?;
        if self.depth.is_none() && matches!(state.depth, DepthTest::Less { .. } | DepthTest::LessEqual { .. }) {
            return Err(Error::MissingDepth);
        }
        self.check_scissor(state.scissor)
    }
}

/// A packed image placed 1:1 on a surface by `blit`.
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub texels: &'a [u32],
}

/// Copy or blend the part of `image` inside `scissor`, row by row, and
/// return the pixels written. It gives exactly the pixels `draw_textured`
/// gives for the image's quad with white vertices, without interpolating
/// a coordinate per pixel, and checks everything before the first write.
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
pub fn blit(surface: &mut Surface<'_>, scissor: Rect, blend: Blend, image: &Image<'_>) -> Result<u64, Error> {
    surface.check_buffers()?;
    surface.check_scissor(scissor)?;
    let (width, height) = (image.width as usize, image.height as usize);
    let sized = (1..=MAX_PIXELS).contains(&image.width) && (1..=MAX_PIXELS).contains(&image.height);
    if !sized || image.texels.len() < width * height {
        return Err(Error::InvalidTexture);
    }
    // The shared part, in surface coordinates.
    let (left, top) = (i64::from(image.x), i64::from(image.y));
    let x0 = left.max(i64::from(scissor.x));
    let y0 = top.max(i64::from(scissor.y));
    let x1 = (left + i64::from(image.width)).min(i64::from(scissor.x + scissor.width));
    let y1 = (top + i64::from(image.height)).min(i64::from(scissor.y + scissor.height));
    if x0 >= x1 || y0 >= y1 {
        return Ok(0);
    }
    let columns = (x1 - x0) as usize;
    for y in y0..y1 {
        let from = (y - top) as usize * width + (x0 - left) as usize;
        let to = y as usize * surface.pitch as usize + x0 as usize;
        let source = &image.texels[from..from + columns];
        let target = &mut surface.color[to..to + columns];
        match blend {
            Blend::Replace => target.copy_from_slice(source),
            Blend::SourceOver => {
                for (pixel, &texel) in target.iter_mut().zip(source) {
                    // Opaque and clear texels need no arithmetic.
                    match texel {
                        0 => {}
                        0xff00_0000.. => *pixel = texel,
                        _ => *pixel = over(texel, *pixel),
                    }
                }
            }
        }
    }
    Ok(columns as u64 * (y1 - y0) as u64)
}

/// One covered pixel, before any depth test.
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub x: u32,
    pub y: u32,
    pub z: u16,
    pub color: u32,
}

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
fn in_range(v: &Vertex) -> bool {
    (-MAX_COORD..=MAX_COORD).contains(&v.x) && (-MAX_COORD..=MAX_COORD).contains(&v.y)
}

/// Twice the signed area of `a b p`, in 1/256 pixel² units. Positive when
/// the three run clockwise on screen.
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
fn edge(a: &Vertex, b: &Vertex, px: i64, py: i64) -> i64 {
    (b.x as i64 - a.x as i64) * (py - a.y as i64) - (b.y as i64 - a.y as i64) * (px - a.x as i64)
}

/// With the triangle ordered clockwise on screen, a top edge runs right
/// along a row and a left edge runs upwards.
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
fn top_left(a: &Vertex, b: &Vertex) -> bool {
    (a.y == b.y && b.x > a.x) || b.y < a.y
}

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
fn lerp(weights: [i64; 3], area: i64, values: [i64; 3]) -> i64 {
    let sum = weights[0] * values[0] + weights[1] * values[1] + weights[2] * values[2];
    (sum + area / 2) / area
}

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
fn channel(color: u32, shift: u32) -> i64 {
    ((color >> shift) & 0xff) as i64
}

/// Visit every pixel of `triangle` inside `scissor`, in row order. The
/// caller has already checked that the scissor and vertices are in range.
///
/// `f` also gets the three barycentric weights, in the order the vertices
/// were given, and their sum.
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
fn visit(
    triangle: &[Vertex; 3],
    scissor: Rect,
    cull: Cull,
    mut f: impl FnMut(Fragment, [i64; 3], i64),
) {
    let [mut a, mut b, c] = *triangle;
    let mut area = edge(&a, &b, c.x as i64, c.y as i64);
    match cull {
        #[cfg(test)]
        Cull::Clockwise if area > 0 => return,
        #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
        Cull::CounterClockwise if area < 0 => return,
        _ => {}
    }
    if area == 0 || scissor.width == 0 || scissor.height == 0 {
        return;
    }
    let swapped = area < 0;
    if swapped {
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
            let given = if swapped {
                [weights[1], weights[0], weights[2]]
            } else {
                weights
            };
            f(
                Fragment {
                    x: x as u32,
                    y: y as u32,
                    z: lerp(weights, area, depth) as u16,
                    color,
                },
                given,
                area,
            );
        }
    }
}

/// Every pixel of one triangle, with interpolated depth and colour, before
/// any depth test. For callers that do their own blending, and for tests.
#[cfg(test)]
pub fn fragments(
    width: u32,
    height: u32,
    scissor: Rect,
    cull: Cull,
    triangle: &[Vertex; 3],
    mut f: impl FnMut(Fragment),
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
        blend: Blend::Replace,
    };
    match surface.check(&state) {
        Ok(()) | Err(Error::ShortColor) => {}
        Err(error) => return Err(error),
    }
    if !triangle.iter().all(in_range) {
        return Err(Error::CoordinateRange);
    }
    visit(triangle, scissor, cull, |fragment, _, _| f(fragment));
    Ok(())
}

/// Draw indexed triangles. Every index and vertex is checked before the
/// first write, so a rejected mesh changes nothing.
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
pub fn draw(
    surface: &mut Surface<'_>,
    state: &State,
    vertices: &[Vertex],
    triangles: &[[u16; 3]],
) -> Result<Stats, Error> {
    raster(surface, state, vertices, triangles, |_, fragment, _, _| {
        fragment.color
    })
}

/// Draw indexed triangles with a texture. `uv[i]` is vertex `i`'s texture
/// coordinate in 1/256 texel (texel centres at +128). The texel is
/// multiplied by the vertex colour, so white vertices show the texture
/// as is. Interpolation is affine (no perspective). As with `draw`,
/// everything is checked before the first write.
#[cfg(test)]
pub fn draw_textured(
    surface: &mut Surface<'_>,
    state: &State,
    vertices: &[Vertex],
    uv: &[[i32; 2]],
    texture: &Texture<'_>,
    triangles: &[[u16; 3]],
) -> Result<Stats, Error> {
    if !texture.valid() {
        return Err(Error::InvalidTexture);
    }
    let in_uv = |c: &[i32; 2]| c.iter().all(|t| (-MAX_UV..=MAX_UV).contains(t));
    if uv.len() < vertices.len() || !uv[..vertices.len()].iter().all(in_uv) {
        return Err(Error::UvRange);
    }
    raster(
        surface,
        state,
        vertices,
        triangles,
        |corners, fragment, weights, area| {
            let at = |k: usize| corners.map(|i| uv[i as usize][k] as i128);
            let lerp = |values: [i128; 3]| {
                let sum: i128 = (0..3).map(|i| weights[i] as i128 * values[i]).sum();
                // Floor, so a coordinate exactly on a texel edge is stable.
                sum.div_euclid(area as i128) as i64
            };
            modulate(texture.sample(lerp(at(0)), lerp(at(1))), fragment.color)
        },
    )
}

/// `draw_textured` with perspective-correct texture coordinates. `w[i]` is
/// vertex `i`'s clip-space w (its distance from the eye along the view
/// direction), in any unit common to the mesh, from 1 to 65535; only the
/// ratios matter.
///
/// A coordinate is interpolated as `sum(b_i * t_i / w_i) / sum(b_i / w_i)`
/// with the exact barycentric weights `b_i`. Both sums are multiplied by
/// `w_0 * w_1 * w_2`, so the whole computation stays in integers (i128)
/// and the floor of the exact rational is taken: no floating point, the
/// same texel on every CPU. With equal `w` it is exactly `draw_textured`.
/// The texel is multiplied by the vertex colour as there; colour and
/// depth stay screen-space linear, as in `draw`.
#[cfg(test)]
pub fn draw_textured_perspective(
    surface: &mut Surface<'_>,
    state: &State,
    vertices: &[Vertex],
    uv: &[[i32; 2]],
    w: &[u16],
    texture: &Texture<'_>,
    triangles: &[[u16; 3]],
) -> Result<Stats, Error> {
    if !texture.valid() {
        return Err(Error::InvalidTexture);
    }
    let in_uv = |c: &[i32; 2]| c.iter().all(|t| (-MAX_UV..=MAX_UV).contains(t));
    if uv.len() < vertices.len() || !uv[..vertices.len()].iter().all(in_uv) {
        return Err(Error::UvRange);
    }
    if w.len() < vertices.len() || w[..vertices.len()].contains(&0) {
        return Err(Error::WRange);
    }
    raster(
        surface,
        state,
        vertices,
        triangles,
        |corners, fragment, weights, _| {
            let ws = corners.map(|i| i128::from(w[i as usize]));
            // b_i / w_i, scaled by w_0 * w_1 * w_2: b_i times the other two.
            let scaled = [
                weights[0] as i128 * ws[1] * ws[2],
                weights[1] as i128 * ws[0] * ws[2],
                weights[2] as i128 * ws[0] * ws[1],
            ];
            let denominator: i128 = scaled.iter().sum();
            let at = |k: usize| {
                let numerator: i128 = (0..3)
                    .map(|i| scaled[i] * uv[corners[i] as usize][k] as i128)
                    .sum();
                numerator.div_euclid(denominator) as i64
            };
            modulate(texture.sample(at(0), at(1)), fragment.color)
        },
    )
}

#[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
fn raster(
    surface: &mut Surface<'_>,
    state: &State,
    vertices: &[Vertex],
    triangles: &[[u16; 3]],
    mut shade: impl FnMut([u16; 3], &Fragment, [i64; 3], i64) -> u32,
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
        visit(
            &corners,
            state.scissor,
            state.cull,
            |fragment, weights, area| {
                stats.covered += 1;
                let at = fragment.y as usize * pitch + fragment.x as usize;
                let (pass, write) = match (state.depth, surface.depth.as_deref()) {
                    #[cfg(test)]
                    (DepthTest::Off, _) => (true, false),
                    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
                    (DepthTest::Less { write }, Some(depth)) => (fragment.z < depth[at], write),
                    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
                    (DepthTest::LessEqual { write }, Some(depth)) => {
                        (fragment.z <= depth[at], write)
                    }
                    // Checked before drawing.
                    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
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
                let color = shade(*triangle, &fragment, weights, area);
                surface.color[at] = match state.blend {
                    Blend::Replace => color,
                    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
                    Blend::SourceOver => over(color, surface.color[at]),
                };
                stats.written += 1;
            },
        )
    }
    Ok(stats)
}

/// A fixed scene used as cross-platform evidence: the host tests and the
/// emulator smoke both render it and must both produce these checksums.
#[cfg(any(test, feature = "qemu-stdvga-raster-smoke", feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
pub mod scene {
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    use super::{Blend, Cull, DepthTest, Error, Rect, State, Stats, Surface, Vertex};

    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub const WIDTH: u32 = 256;
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub const HEIGHT: u32 = 160;
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub const PIXELS: usize = (WIDTH * HEIGHT) as usize;
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub const CLEAR_COLOR: u32 = 0xff10_1820;
    /// FNV-1a 64 of the colour buffer: row-major, little-endian pixels.
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub const COLOR_FNV: u64 = 0x73f2_d32d_4391_e05c;
    /// FNV-1a 64 of the depth buffer: row-major, little-endian values.
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub const DEPTH_FNV: u64 = 0x0cab_2ba4_4925_c7fd;
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub const COVERED: u64 = 31_884;
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub const WRITTEN: u64 = 26_596;

    /// Coordinates in 1/16 pixel, deliberately off the pixel grid.
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    const fn v(x: i32, y: i32, z: u16, color: u32) -> Vertex {
        Vertex { x, y, z, color }
    }

    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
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

    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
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
                blend: Blend::Replace,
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
                blend: Blend::Replace,
            },
            &[[6, 7, 8], [9, 10, 11]],
        ),
    ];

    /// Clear `color` and `depth` (each at least `PIXELS` long, pitch
    /// `WIDTH`) and draw the scene.
    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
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

    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
    pub fn color_fnv(color: &[u32]) -> u64 {
        let mut hash = Fnv::new();
        color
            .iter()
            .for_each(|pixel| hash.bytes(&pixel.to_le_bytes()));
        hash.0
    }

    #[cfg(any(test, feature = "qemu-stdvga-raster-smoke"))]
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
            blend: Blend::Replace,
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
            blend: Blend::Replace,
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

    #[test]
    fn div255_rounds_to_nearest_everywhere() {
        for t in 0..=255 * 255 {
            assert_eq!(div255(t), (2 * t + 255) / 510, "{t}");
        }
    }

    #[test]
    fn modulate_and_over_match_exact_arithmetic() {
        let near = |num: u32, den: u32| (2 * num + den) / (2 * den);
        for a in (0..=255).step_by(3) {
            for b in (0..=255).step_by(5) {
                let (pa, pb) = (a * 0x0101_0101u32, b * 0x0101_0101u32);
                assert_eq!(modulate(pa, pb), near(a * b, 255) * 0x0101_0101);
                // Premultiplied source: every channel at most its alpha.
                for c in (0..=a).step_by(7) {
                    let src = (a << 24) | (c << 16) | (c << 8) | c;
                    let dst = (b << 24) | (b << 16) | (b << 8) | b;
                    let out = over(src, dst);
                    assert_eq!(out >> 24, a + near(b * (255 - a), 255));
                    assert_eq!(out & 0xff, c + near(b * (255 - a), 255));
                }
            }
        }
        assert_eq!(over(0xff12_3456, 0xffab_cdef), 0xff12_3456);
        assert_eq!(over(0, 0xffab_cdef), 0xffab_cdef);
        // Not premultiplied: saturates instead of wrapping.
        assert_eq!(over(0x00ff_ffff, 0xffff_ffff), 0xffff_ffff);
    }

    fn texture_pixels() -> [u32; 256] {
        let mut rng = Rng(0x7e57_ab1e);
        [0; 256].map(|_| rng.next() as u32)
    }

    fn textured_quad(
        size: i32,
        span: i32,
        wrap: Wrap,
        tint: u32,
        blend: Blend,
        color: &mut [u32; (W * H) as usize],
    ) -> Stats {
        let texels = texture_pixels();
        let texture = Texture {
            width: 16,
            height: 16,
            texels: &texels,
            wrap,
        };
        let corner = |x: i32, y: i32| Vertex::at(x, y, 0, tint);
        let vertices = [
            corner(0, 0),
            corner(size, 0),
            corner(size, size),
            corner(0, size),
        ];
        let s = span << UV_BITS;
        let uv = [[0, 0], [s, 0], [s, s], [0, s]];
        let mut surface = Surface {
            width: W,
            height: H,
            pitch: W,
            color,
            depth: None,
        };
        let st = State {
            blend,
            ..state(DepthTest::Off)
        };
        draw_textured(
            &mut surface,
            &st,
            &vertices,
            &uv,
            &texture,
            &[[0, 1, 2], [0, 2, 3]],
        )
        .unwrap()
    }

    #[test]
    fn a_texture_mapped_one_to_one_is_copied_exactly() {
        let texels = texture_pixels();
        let mut color = [0u32; (W * H) as usize];
        let stats = textured_quad(16, 16, Wrap::Clamp, 0xffff_ffff, Blend::Replace, &mut color);
        assert_eq!(stats.written, 256);
        for y in 0..H as usize {
            for x in 0..W as usize {
                let want = if x < 16 && y < 16 {
                    texels[y * 16 + x]
                } else {
                    0
                };
                assert_eq!(color[y * W as usize + x], want, "{x},{y}");
            }
        }
    }

    /// Every placement on and off each edge, clipped and not, blended and
    /// not: `blit` is the textured quad, pixel for pixel.
    #[test]
    fn a_blit_is_exactly_the_textured_quad() {
        const PITCH: usize = 23;
        let mut seed = 0x9e37_79b9u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let mut before = [0u32; PITCH * 17];
        before.fill_with(&mut next);
        for round in 0..3000 {
            let (width, height) = (1 + next() % 24, 1 + next() % 24);
            let (x, y) = ((next() % 48) as i32 - 24, (next() % 42) as i32 - 24);
            let texels: Vec<u32> = (0..width * height)
                .map(|_| match next() % 4 {
                    0 => 0,
                    1 => next() | 0xff00_0000,
                    _ => next(),
                })
                .collect();
            let (sx, sy) = (next() % 21, next() % 18);
            let scissor = Rect { x: sx, y: sy, width: next() % (21 - sx), height: next() % (18 - sy) };
            let blend = if round % 2 == 0 { Blend::Replace } else { Blend::SourceOver };
            let (mut quad, mut copied) = (before, before);
            let surface = |color| Surface { width: 20, height: 17, pitch: PITCH as u32, color, depth: None };
            let (x1, y1) = (x + width as i32, y + height as i32);
            let vertices = [(x, y), (x1, y), (x1, y1), (x, y1)].map(|(x, y)| Vertex::at(x, y, 0, u32::MAX));
            let (u, v) = ((width as i32) << UV_BITS, (height as i32) << UV_BITS);
            let texture = Texture { width, height, texels: &texels, wrap: Wrap::Clamp };
            let state = State { scissor, cull: Cull::None, depth: DepthTest::Off, blend };
            let drawn = draw_textured(
                &mut surface(&mut quad), &state, &vertices, &[[0, 0], [u, 0], [u, v], [0, v]], &texture,
                &[[0, 1, 2], [0, 2, 3]],
            );
            let image = Image { x, y, width, height, texels: &texels };
            let written = blit(&mut surface(&mut copied), scissor, blend, &image);
            assert_eq!(written, drawn.map(|stats| stats.written), "round {round}");
            assert!(copied == quad, "round {round}");
        }
    }

    #[test]
    fn a_rejected_blit_writes_nothing() {
        let texels = [0xffff_ffffu32; 16];
        let mut color = [7u32; 64];
        let full = Rect { x: 0, y: 0, width: 8, height: 8 };
        let image = Image { x: 0, y: 0, width: 4, height: 4, texels: &texels };
        let mut try_blit = |height, scissor, image: &Image<'_>| {
            blit(&mut Surface { width: 8, height, pitch: 8, color: &mut color, depth: None }, scissor, Blend::Replace, image)
        };
        assert_eq!(try_blit(0, full, &image), Err(Error::InvalidSurface));
        assert_eq!(try_blit(9, full, &image), Err(Error::ShortColor));
        assert_eq!(try_blit(8, Rect { x: 1, ..full }, &image), Err(Error::ScissorOutside));
        assert_eq!(try_blit(8, Rect { x: u32::MAX, ..full }, &image), Err(Error::ScissorOutside));
        assert_eq!(try_blit(8, full, &Image { height: 5, ..image }), Err(Error::InvalidTexture));
        assert_eq!(try_blit(8, full, &Image { width: 0, ..image }), Err(Error::InvalidTexture));
        assert_eq!(try_blit(8, full, &Image { x: i32::MAX, y: i32::MIN, ..image }), Ok(0));
        assert_eq!(color, [7u32; 64]);
    }

    #[test]
    fn coordinates_past_the_edge_repeat_or_clamp() {
        let texels = texture_pixels();
        // 24 pixels showing 48 texels: every other texel, wrapping once.
        for wrap in [Wrap::Repeat, Wrap::Clamp] {
            let mut color = [0u32; (W * H) as usize];
            textured_quad(24, 48, wrap, 0xffff_ffff, Blend::Replace, &mut color);
            for y in 0..24usize {
                for x in 0..24usize {
                    let (u, v) = (2 * x + 1, 2 * y + 1);
                    let (u, v) = match wrap {
                        Wrap::Repeat => (u % 16, v % 16),
                        Wrap::Clamp => (u.min(15), v.min(15)),
                    };
                    assert_eq!(
                        color[y * W as usize + x],
                        texels[v * 16 + u],
                        "{wrap:?} {x},{y}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_vertex_colour_tints_and_blending_composites() {
        let texels = texture_pixels();
        let mut tinted = [0u32; (W * H) as usize];
        textured_quad(
            16,
            16,
            Wrap::Clamp,
            0x8080_8080,
            Blend::Replace,
            &mut tinted,
        );
        assert_eq!(
            tinted[5 * W as usize + 7],
            modulate(texels[5 * 16 + 7], 0x8080_8080)
        );

        let mut color = [0xff20_4060u32; (W * H) as usize];
        textured_quad(
            16,
            16,
            Wrap::Clamp,
            0x8080_8080,
            Blend::SourceOver,
            &mut color,
        );
        for (i, &texel) in texels.iter().enumerate() {
            let (x, y) = (i % 16, i / 16);
            // Make the tinted texel premultiplied before comparing.
            let src = modulate(texel, 0x8080_8080);
            assert_eq!(color[y * W as usize + x], over(src, 0xff20_4060));
        }
        assert_eq!(color[20 * W as usize + 20], 0xff20_4060);
    }

    #[test]
    fn a_bad_texture_or_uv_writes_nothing() {
        let texels = texture_pixels();
        let mut color = [0x5a5a_5a5au32; (W * H) as usize];
        let vertices = [
            Vertex::at(0, 0, 0, !0),
            Vertex::at(8, 0, 0, !0),
            Vertex::at(0, 8, 0, !0),
        ];
        let good = Texture {
            width: 16,
            height: 16,
            texels: &texels,
            wrap: Wrap::Clamp,
        };
        let mut surface = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut color,
            depth: None,
        };
        let st = state(DepthTest::Off);
        let tri = [[0, 1, 2]];
        let uv = [[0, 0], [256, 0], [0, 256]];
        let short = Texture {
            texels: &texels[..255],
            ..good
        };
        let empty = Texture { width: 0, ..good };
        assert_eq!(
            draw_textured(&mut surface, &st, &vertices, &uv, &short, &tri),
            Err(Error::InvalidTexture)
        );
        assert_eq!(
            draw_textured(&mut surface, &st, &vertices, &uv, &empty, &tri),
            Err(Error::InvalidTexture)
        );
        assert_eq!(
            draw_textured(&mut surface, &st, &vertices, &uv[..2], &good, &tri),
            Err(Error::UvRange)
        );
        let far = [[0, 0], [MAX_UV + 1, 0], [0, 256]];
        assert_eq!(
            draw_textured(&mut surface, &st, &vertices, &far, &good, &tri),
            Err(Error::UvRange)
        );
        assert_eq!(
            draw_textured(&mut surface, &st, &vertices, &uv, &good, &[[0, 1, 3]]),
            Err(Error::IndexRange)
        );
        drop(surface);
        assert!(color.iter().all(|&c| c == 0x5a5a_5a5a));
    }

    #[test]
    fn the_largest_texture_coordinates_do_not_overflow() {
        let texels = texture_pixels();
        let texture = Texture {
            width: 16,
            height: 16,
            texels: &texels,
            wrap: Wrap::Repeat,
        };
        let far = MAX_COORD;
        let vertices = [
            Vertex {
                x: -far,
                y: -far,
                z: 0,
                color: !0,
            },
            Vertex {
                x: far,
                y: -far,
                z: 0,
                color: !0,
            },
            Vertex {
                x: 0,
                y: far,
                z: 0,
                color: !0,
            },
        ];
        let uv = [[-MAX_UV, -MAX_UV], [MAX_UV, -MAX_UV], [0, MAX_UV]];
        let mut color = [0u32; (W * H) as usize];
        let mut surface = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut color,
            depth: None,
        };
        let stats = draw_textured(
            &mut surface,
            &state(DepthTest::Off),
            &vertices,
            &uv,
            &texture,
            &[[0, 1, 2]],
        )
        .unwrap();
        assert_eq!(stats.written, (W * H) as u64);
        // Vertices and coordinates scale alike: 4 texels per pixel, so
        // pixel centre (x + 1/2) lands in texel 4x + 2, wrapped.
        for y in 0..H as usize {
            for x in 0..W as usize {
                let (u, v) = ((4 * x + 2) % 16, (4 * y + 2) % 16);
                assert_eq!(color[y * W as usize + x], texels[v * 16 + u], "{x},{y}");
            }
        }
    }

    /// A 256x256 texture whose texel holds its own coordinates, so a drawn
    /// pixel shows which texel was sampled: green = row, blue = column.
    fn coordinate_texels() -> Vec<u32> {
        (0..256u32 * 256).map(|i| 0xff00_0000 | ((i / 256) << 8) | (i % 256)).collect()
    }

    /// Draw with `draw_textured_perspective` when `w` is given, else with
    /// `draw_textured`, on a `width` x `height` surface cleared to 0.
    fn draw_uv(
        width: u32,
        height: u32,
        vertices: &[Vertex],
        uv: &[[i32; 2]],
        w: Option<&[u16]>,
        triangles: &[[u16; 3]],
    ) -> (Vec<u32>, Stats) {
        let texels = coordinate_texels();
        let texture = Texture {
            width: 256,
            height: 256,
            texels: &texels,
            wrap: Wrap::Repeat,
        };
        let mut color = vec![0u32; (width * height) as usize];
        let mut surface = Surface {
            width,
            height,
            pitch: width,
            color: &mut color,
            depth: None,
        };
        let st = State {
            scissor: Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            ..state(DepthTest::Off)
        };
        let stats = match w {
            Some(w) => draw_textured_perspective(
                &mut surface, &st, vertices, uv, w, &texture, triangles,
            ),
            None => draw_textured(&mut surface, &st, vertices, uv, &texture, triangles),
        }
        .unwrap();
        (color, stats)
    }

    #[test]
    fn equal_w_draws_exactly_what_the_affine_path_draws() {
        let mut rng = Rng(0x5eed_9e75);
        for round in 0..400 {
            let corner = |rng: &mut Rng| Vertex {
                x: rng.range(-8 * 16, 40 * 16),
                y: rng.range(-8 * 16, 32 * 16),
                z: 0,
                color: if round % 2 == 0 { !0 } else { rng.next() as u32 },
            };
            let vertices = [corner(&mut rng), corner(&mut rng), corner(&mut rng)];
            let uv = [0; 3].map(|_| [rng.range(-MAX_UV, MAX_UV), rng.range(-MAX_UV, MAX_UV)]);
            let k = rng.range(1, 65535) as u16;
            let affine = draw_uv(W, H, &vertices, &uv, None, &[[0, 1, 2]]);
            let perspective = draw_uv(W, H, &vertices, &uv, Some(&[k; 3]), &[[0, 1, 2]]);
            assert_eq!(affine, perspective, "round {round}, w {k}");
        }
    }

    #[test]
    fn perspective_coordinates_match_a_floating_point_reference() {
        let mut rng = Rng(0x0dd_ba11);
        let (mut checked, mut near_edge) = (0u64, 0u64);
        for _ in 0..300 {
            let corner = |rng: &mut Rng| Vertex {
                x: rng.range(-4 * 16, 36 * 16),
                y: rng.range(-4 * 16, 28 * 16),
                z: 0,
                color: !0,
            };
            let vertices = [corner(&mut rng), corner(&mut rng), corner(&mut rng)];
            let uv = [0; 3].map(|_| [rng.range(0, 255 << UV_BITS), rng.range(0, 255 << UV_BITS)]);
            let w = [0; 3].map(|_| rng.range(1, 65535) as u16);
            let (color, _) = draw_uv(W, H, &vertices, &uv, Some(&w), &[[0, 1, 2]]);
            let (affine, _) = draw_uv(W, H, &vertices, &uv, None, &[[0, 1, 2]]);
            let p = vertices.map(|v| (v.x as f64 / 16.0, v.y as f64 / 16.0));
            let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[1].1 - p[0].1) * (p[2].0 - p[0].0);
            for y in 0..H {
                for x in 0..W {
                    let at = (y * W + x) as usize;
                    // Same coverage as the affine path.
                    assert_eq!(color[at] == 0, affine[at] == 0);
                    if color[at] == 0 {
                        continue;
                    }
                    let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                    let b = |i: usize, j: usize| {
                        ((p[j].0 - p[i].0) * (cy - p[i].1) - (p[j].1 - p[i].1) * (cx - p[i].0)) / area
                    };
                    let bary = [b(1, 2), b(2, 0), b(0, 1)];
                    let q: [f64; 3] = core::array::from_fn(|i| bary[i] / w[i] as f64);
                    let qs: f64 = q.iter().sum();
                    for (k, shift) in [(0usize, 0u32), (1, 8)] {
                        let t: f64 = (0..3).map(|i| q[i] * uv[i][k] as f64).sum::<f64>() / qs / 256.0;
                        let got = (color[at] >> shift) & 0xff;
                        let frac = t - t.floor();
                        if frac < 1e-6 || frac > 1.0 - 1e-6 {
                            near_edge += 1;
                            assert!(got == (t.floor() as i64 & 255) as u32 || got == ((t.round() as i64 - 1) & 255) as u32 || got == (t.round() as i64 & 255) as u32);
                        } else {
                            assert_eq!(got, (t.floor() as i64 & 255) as u32, "{x},{y} k{k} t={t}");
                        }
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 20_000, "{checked}");
        assert!(near_edge * 100 < checked, "{near_edge} of {checked}");
    }

    /// A floor seen from a level eye: f = 64 px, eye 4 units up, centre
    /// column 64. The floor rectangle X in [-2, 2], Z in [2, 8] projects
    /// to whole pixels: near edge at y = 128, far edge at y = 32. On every
    /// screen row the floor has one depth, so v (along Z) is constant.
    fn floor_quad() -> ([Vertex; 4], [[i32; 2]; 4], [u16; 4]) {
        let v = |x, y| Vertex::at(x, y, 0, !0);
        let vertices = [v(0, 128), v(128, 128), v(80, 32), v(48, 32)];
        // u = 16 (X + 2) texels, v = 16 (Z - 2) texels.
        let t = |u: i32, v: i32| [u << UV_BITS, v << UV_BITS];
        let uv = [t(0, 0), t(64, 0), t(64, 96), t(0, 96)];
        (vertices, uv, [2, 2, 8, 8])
    }

    #[test]
    fn a_receding_floor_keeps_each_row_on_its_true_texel_row() {
        let (vertices, uv, w) = floor_quad();
        let mesh = [[0, 1, 2], [0, 2, 3]];
        let (color, stats) = draw_uv(160, 140, &vertices, &uv, Some(&w), &mesh);
        let (affine, _) = draw_uv(160, 140, &vertices, &uv, None, &mesh);
        assert!(stats.written > 5000);
        let mut affine_rows_wrong = 0;
        for y in 32..128u32 {
            let row: Vec<u32> = (0..160)
                .map(|x| color[(y * 160 + x) as usize])
                .filter(|&c| c != 0)
                .collect();
            assert!(!row.is_empty(), "row {y}");
            // True depth at the pixel centre: Z = 256 / (y + 1/2) = 512 / (2y + 1), so the
            // texel row is floor(16 (Z - 2)) = floor((8192 - 32 (2y + 1)) / (2y + 1)).
            let d = 2 * y as i64 + 1;
            let want = (8192 - 32 * d).div_euclid(d) as u32;
            assert!(row.iter().all(|c| (c >> 8) & 0xff == want), "row {y}");
            // Along the row, u follows the true X: floor(16 (X + 2)) with
            // X = (x + 1/2 - 64) Z / 64.
            for x in 0..160u32 {
                let c = color[(y * 160 + x) as usize];
                if c != 0 {
                    let num = 16 * (2 * x as i64 + 1 - 128) * 256 + 32 * 64 * d;
                    let u = num.div_euclid(64 * d) as u32;
                    assert_eq!(c & 0xff, u, "{x},{y}");
                }
            }
            let wrong = (0..160)
                .map(|x| (y * 160 + x) as usize)
                .any(|at| affine[at] != color[at]);
            affine_rows_wrong += usize::from(wrong);
        }
        // The affine path puts most rows on the wrong texels: v is linear in
        // y instead of following 1 / Z, and u bends across the diagonal.
        assert!(affine_rows_wrong > 80, "{affine_rows_wrong}");
    }

    #[test]
    fn zero_or_missing_w_writes_nothing() {
        let texels = coordinate_texels();
        let texture = Texture {
            width: 256,
            height: 256,
            texels: &texels,
            wrap: Wrap::Repeat,
        };
        let vertices = [
            Vertex::at(0, 0, 0, !0),
            Vertex::at(8, 0, 0, !0),
            Vertex::at(0, 8, 0, !0),
        ];
        let uv = [[0, 0], [256, 0], [0, 256]];
        let mut color = [0x5a5a_5a5au32; (W * H) as usize];
        let mut surface = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut color,
            depth: None,
        };
        let st = state(DepthTest::Off);
        let tri = [[0, 1, 2]];
        for (w, why) in [
            (&[1u16, 0, 1][..], Error::WRange),
            (&[1, 1][..], Error::WRange),
            (&[][..], Error::WRange),
        ] {
            assert_eq!(
                draw_textured_perspective(&mut surface, &st, &vertices, &uv, w, &texture, &tri),
                Err(why)
            );
        }
        assert_eq!(
            draw_textured_perspective(&mut surface, &st, &vertices, &uv[..2], &[1; 3], &texture, &tri),
            Err(Error::UvRange)
        );
        assert_eq!(
            draw_textured_perspective(&mut surface, &st, &vertices, &uv, &[1; 3], &texture, &[[0, 1, 3]]),
            Err(Error::IndexRange)
        );
        drop(surface);
        assert!(color.iter().all(|&c| c == 0x5a5a_5a5a));
    }

    #[test]
    fn the_largest_coordinates_and_w_ratios_do_not_overflow() {
        let far = MAX_COORD;
        let v = |x, y| Vertex {
            x,
            y,
            z: 0,
            color: !0,
        };
        let vertices = [v(-far, -far), v(far, -far), v(0, far)];
        let uv = [[-MAX_UV, -MAX_UV], [MAX_UV, -MAX_UV], [0, MAX_UV]];
        for w in [[1, 65535, 65535], [65535, 1, 1], [65535; 3], [1; 3]] {
            let (color, stats) = draw_uv(W, H, &vertices, &uv, Some(&w), &[[0, 1, 2]]);
            assert_eq!(stats.written, (W * H) as u64, "{w:?}");
            assert!(color.iter().all(|&c| c >> 24 == 0xff));
        }
        let (equal, _) = draw_uv(W, H, &vertices, &uv, Some(&[65535; 3]), &[[0, 1, 2]]);
        assert_eq!(equal, draw_uv(W, H, &vertices, &uv, None, &[[0, 1, 2]]).0);
    }

}
