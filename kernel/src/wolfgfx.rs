//! WolfGFX command lists and their software reference backend (ADR-0348).
//!
//! A program draws by handing the desktop a command list: a byte string
//! of commands, each an opcode byte and its little-endian operands. The
//! whole list is checked before the first pixel changes, so a malformed
//! list draws nothing. The software backend then runs it on a window's
//! surface: opaque 0xAARRGGBB pixels the WolfDisplay compositor shows.
//! Colours in commands are straight (not premultiplied) ARGB; alpha below
//! 255 blends source-over, and the surface stays opaque.
//!
//! | op | command | operands |
//! |---|---|---|
//! | 1 | CLEAR | colour u32 (alpha ignored) |
//! | 2 | RECT | x i16, y i16, w u16, h u16, colour u32 |
//! | 3 | LINE | x0 i16, y0 i16, x1 i16, y1 i16, colour u32 |
//! | 4 | TEXT | x i16, y i16, colour u32, scale u8 (1..=4), len u8, UTF-8 |
//! | 5 | BITMAP | x i16, y i16, w u8, h u8, w*h colours u32 |
//! | 6 | CLIP | x i16, y i16, w u16, h u16 (w or h 0: the whole surface) |
//! | 7 | DEPTH | mode u8: 0 off, 1 on with the buffer cleared to far |
//! | 8 | TRIANGLE | 3 vertices: x i16, y i16, z u16, colour u32, u u8, v u8 |
//! | 9 | TEXTURE | slot u8 (0..4), w u8, h u8 (1..=16), w*h colours u32 |
//! | 10 | SHADER | n u8 (0..=64), n WolfIR instructions of 4 bytes |
//! | 11 | MATRIX | 12 i32, 16.16 fixed point: a 3x4 matrix, row by row |
//! | 12 | VIEW | cx i16, cy i16, focal u16 |
//! | 13 | TRIANGLE3D | 3 vertices: x i16, y i16, z i16, colour u32, u u8, v u8 |
//! | 14 | RASTER | flags u8: bit 0 clip, bit 1 perspective, bit 2 blend |
//! | 15 | IMAGE | id u32, sx u16, sy u16, w u16, h u16, x i16, y i16 |
//! | 16 | STRETCH | as IMAGE, then dw u16, dh u16 |
//!
//! Places and sizes are units; a surface has `percent` pixels to a hundred
//! of them, as the finest screen does (ADR-0457), so what a list draws has
//! the detail of its size there. Unit `n` begins at pixel n * percent / 100,
//! rounded up. At 100 a unit is a pixel.
//!
//! 3D (ADR-0359): triangles are filled with colour, depth and texture
//! coordinates interpolated across them. With DEPTH on, a pixel is drawn
//! only if nearer (smaller z) than what is there, and its z kept. With a
//! SHADER (n > 0) each pixel's colour is what its WolfIR program
//! (`wolfir`) gives from the pixel's inputs and the list's textures;
//! n = 0 goes back to the interpolated colour. TRIANGLE3D transforms its
//! vertices by MATRIX into view space and projects them through VIEW:
//! x = cx + focal * x / z, y = cy - focal * y / z, depth = 16 z for z up to 4095; a
//! triangle with a vertex nearer than z = 1 is not drawn. Textures,
//! shader, matrix and view last until the list ends. The work a list may
//! do is bounded: triangles past `FRAGMENT_BUDGET` covered pixels (times
//! the shader's length) are skipped and counted.
//!
//! RASTER (ADR-0380) turns on, for the rest of the list, what ADR-0359 left
//! out; with no RASTER a list draws exactly as before. `RASTER_CLIP` cuts a
//! TRIANGLE3D at z = 1 in view space and draws the part in front, so only
//! a triangle wholly nearer is skipped. `RASTER_PERSPECTIVE` interpolates a
//! TRIANGLE3D's colour, texture coordinates and depth correctly for
//! perspective, weighting each vertex by 1 / z. `RASTER_BLEND` draws
//! triangles source-over with their vertices' interpolated alpha; blended
//! pixels are depth-tested but leave the depth buffer as it was.
//!
//! IMAGE (ADR-0382) draws the `w` x `h` part at (`sx`, `sy`) of one of the
//! drawing program's own WolfGPU images at (`x`, `y`), source-over with
//! each pixel's alpha. The caller says which images the program has
//! ([`Images`]); a list that names any other image, or a part outside
//! one, draws nothing. STRETCH draws it over `dw` x `dh` units instead: a
//! part with as many pixels as those take is copied pixel by pixel.
//!
//! Every pixel a command writes is inside the clip and the surface, and a
//! list writes at most `PIXEL_BUDGET`; text is set as everywhere on the
//! desktop, in every script there is a font for. Nothing here touches a
//! GPU: a hardware WolfGPU backend must give the same pixels.

#[cfg(test)]
#[path = "terminal_render.rs"]
mod terminal_render;
#[cfg(not(test))]
use crate::terminal_render;
#[cfg(test)]
#[path = "text_line.rs"]
mod text_line;
#[cfg(not(test))]
use crate::text_line;
#[cfg(test)]
#[path = "wolfir.rs"]
mod wolfir;
#[cfg(not(test))]
use crate::wolfir;
use wolfos_model::display_viewport::{Area, Viewport};
use wolfos_model::paint::{Glyphs, Map, Painter, detailed};

pub const CLEAR: u8 = 1;
pub const RECT: u8 = 2;
pub const LINE: u8 = 3;
pub const TEXT: u8 = 4;
pub const BITMAP: u8 = 5;
pub const CLIP: u8 = 6;
pub const DEPTH: u8 = 7;
pub const TRIANGLE: u8 = 8;
pub const TEXTURE: u8 = 9;
pub const SHADER: u8 = 10;
pub const MATRIX: u8 = 11;
pub const VIEW: u8 = 12;
pub const TRIANGLE3D: u8 = 13;
pub const RASTER: u8 = 14;
pub const IMAGE: u8 = 15;
pub const STRETCH: u8 = 16;

/// RASTER flags.
pub const RASTER_CLIP: u8 = 1;
pub const RASTER_PERSPECTIVE: u8 = 2;
pub const RASTER_BLEND: u8 = 4;
/// The largest texture side.
pub const MAX_TEXTURE: usize = 16;
/// Pixels a list's triangles may cover, each weighted by the shader's
/// length plus one, before further triangles are skipped.
pub const FRAGMENT_BUDGET: u64 = 16_000_000;

/// Pixels a list may write besides its triangles': the most a full list
/// writes at 100 percent. Whatever would go past it is not drawn.
pub const PIXEL_BUDGET: u64 = MAX_COMMANDS as u64 * 1024 * 768;

/// The longest command list one call takes.
pub const MAX_LIST: usize = 4096;
/// The most commands in one list.
pub const MAX_COMMANDS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// An opcode WolfGFX does not know.
    Opcode { at: usize },
    /// The list ends inside a command.
    Truncated { at: usize },
    /// TEXT that is not UTF-8, or a scale out of range.
    Text { at: usize },
    /// A depth mode, texture slot or size out of range, or a shader that
    /// fails WolfIR's check.
    Operand { at: usize },
    TooLong,
    TooMany,
}

/// The images a list's IMAGE commands may draw from: the drawing
/// program's own.
pub trait Images {
    /// Image `id`'s width, height and pixels, row by row, or `None` if the
    /// program has no image `id`.
    fn image(&self, id: u32) -> Option<(u32, u32, &[u32])>;
}

/// A pixel rectangle: x, y, width, height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    fn union(self, other: Rect) -> Rect {
        if self.w == 0 || self.h == 0 {
            return other;
        }
        if other.w == 0 || other.h == 0 {
            return self;
        }
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = (self.x + self.w).max(other.x + other.w);
        let bottom = (self.y + self.h).max(other.y + other.h);
        Rect { x, y, w: right - x, h: bottom - y }
    }
}

/// A window's pixels, row by row: `width` x `height` units with `percent`
/// pixels to a hundred of them.
pub struct Surface<'a> {
    pub pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
    pub percent: u16,
}

impl Surface<'_> {
    /// Its size in pixels.
    fn size(&self) -> (u32, u32) {
        (detailed(self.width, self.percent), detailed(self.height, self.percent))
    }
}

/// What a list did: how many commands ran and the area they changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub commands: usize,
    pub damage: Option<Rect>,
    /// What was not drawn: over a budget, or a triangle nearer than z = 1.
    pub skipped: usize,
}

/// One command's length from its first byte, or why it has none.
fn length(list: &[u8], at: usize) -> Result<usize, Error> {
    let need = |n: usize| if at + n <= list.len() { Ok(n) } else { Err(Error::Truncated { at }) };
    match list[at] {
        CLEAR => need(5),
        RECT | CLIP => need(if list[at] == RECT { 13 } else { 9 }),
        LINE => need(13),
        TEXT => {
            need(11)?;
            let (scale, len) = (list[at + 9], usize::from(list[at + 10]));
            let n = need(11 + len)?;
            if !(1..=4).contains(&scale) || core::str::from_utf8(&list[at + 11..at + n]).is_err() {
                return Err(Error::Text { at });
            }
            Ok(n)
        }
        BITMAP => {
            need(7)?;
            let (w, h) = (usize::from(list[at + 5]), usize::from(list[at + 6]));
            need(7 + 4 * w * h)
        }
        DEPTH => {
            let n = need(2)?;
            if list[at + 1] > 1 {
                return Err(Error::Operand { at });
            }
            Ok(n)
        }
        TRIANGLE | TRIANGLE3D => need(37),
        TEXTURE => {
            need(4)?;
            let (slot, w, h) = (usize::from(list[at + 1]), usize::from(list[at + 2]), usize::from(list[at + 3]));
            if slot >= wolfir::TEXTURES || !(1..=MAX_TEXTURE).contains(&w) || !(1..=MAX_TEXTURE).contains(&h) {
                return Err(Error::Operand { at });
            }
            need(4 + 4 * w * h)
        }
        SHADER => {
            need(2)?;
            let n = need(2 + 4 * usize::from(list[at + 1]))?;
            if n > 2 && wolfir::check(&list[at + 2..at + n]).is_err() {
                return Err(Error::Operand { at });
            }
            Ok(n)
        }
        MATRIX => need(49),
        VIEW => need(7),
        IMAGE => {
            let n = need(17)?;
            if u16_at(list, at + 9) == 0 || u16_at(list, at + 11) == 0 {
                return Err(Error::Operand { at });
            }
            Ok(n)
        }
        STRETCH => {
            let n = need(21)?;
            if [9, 11, 17, 19].iter().any(|&side| u16_at(list, at + side) == 0) {
                return Err(Error::Operand { at });
            }
            Ok(n)
        }
        RASTER => {
            let n = need(2)?;
            if list[at + 1] & !(RASTER_CLIP | RASTER_PERSPECTIVE | RASTER_BLEND) != 0 {
                return Err(Error::Operand { at });
            }
            Ok(n)
        }
        _ => Err(Error::Opcode { at }),
    }
}

/// Give `each` the text a list writes, for the screen reader (ADR-0460).
/// Ends where the list is not one `check` accepts.
pub fn words(list: &[u8], each: &mut dyn FnMut(&str)) {
    let mut at = 0;
    while at < list.len() {
        let Ok(n) = length(list, at) else { return };
        if list[at] == TEXT && let Ok(text) = core::str::from_utf8(&list[at + 11..at + n]) {
            each(text);
        }
        at += n;
    }
}

/// Check a whole list: how many commands it holds.
pub fn check(list: &[u8]) -> Result<usize, Error> {
    if list.len() > MAX_LIST {
        return Err(Error::TooLong);
    }
    let (mut at, mut count) = (0, 0);
    while at < list.len() {
        at += length(list, at)?;
        count += 1;
        if count > MAX_COMMANDS {
            return Err(Error::TooMany);
        }
    }
    Ok(count)
}

fn i16_at(b: &[u8], at: usize) -> i32 {
    i32::from(i16::from_le_bytes([b[at], b[at + 1]]))
}
fn u16_at(b: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes([b[at], b[at + 1]]))
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Straight-alpha `color` over the opaque pixel `dst`.
pub fn blend(color: u32, dst: u32) -> u32 {
    let a = color >> 24;
    if a == 255 {
        return color;
    }
    if a == 0 {
        return dst;
    }
    let mix = |shift: u32| {
        let s = (color >> shift) & 0xff;
        let d = (dst >> shift) & 0xff;
        ((s * a + d * (255 - a) + 127) / 255) << shift
    };
    0xff00_0000 | mix(16) | mix(8) | mix(0)
}

struct Canvas<'s, 'a> {
    surface: &'s mut Surface<'a>,
    /// Pixels in a row of the surface.
    row: usize,
    /// x0, y0, x1, y1, exclusive at the end; always inside the surface.
    clip: (i32, i32, i32, i32),
    /// The same in pixels, as is `damage`.
    pixels: (i32, i32, i32, i32),
    damage: Option<Rect>,
    /// Pixels the list may still write.
    left: u64,
    skipped: usize,
}

/// One vertex on the surface: position, depth, colour and texture
/// coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Vertex {
    x: i32,
    y: i32,
    z: i32,
    color: u32,
    u: i32,
    v: i32,
    /// The vertex's weight in every mix: 1, or 2^48 / its view-space z
    /// (16.16) for perspective-correct attributes.
    q: i64,
}

/// A TRIANGLE3D vertex in view space, 16.16, before projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ViewVertex {
    x: i64,
    y: i64,
    z: i64,
    color: u32,
    u: i32,
    v: i32,
}

/// Nearest view-space z a vertex may have: 1, in 16.16.
const NEAR: i64 = 1 << 16;
/// `q` is this over the view-space z.
const PERSPECTIVE_ONE: i64 = 1 << 48;

/// What a list's 3D commands set, for the rest of the list.
struct Scene<'l, 'd> {
    /// The depth buffer, as large as the surface, if the caller gave one.
    depth: Option<&'d mut [u16]>,
    testing: bool,
    textures: [[u32; MAX_TEXTURE * MAX_TEXTURE]; wolfir::TEXTURES],
    sizes: [(usize, usize); wolfir::TEXTURES],
    shader: &'l [u8],
    matrix: [i64; 12],
    view: (i64, i64, i64),
    budget: u64,
    skipped: usize,
    /// RASTER flags.
    raster: u8,
    /// The surface's pixels to a hundred units.
    percent: u16,
}

impl Scene<'_, '_> {
    fn vertex(b: &[u8], at: usize, three: bool) -> (i32, i32, i32, u32, i32, i32) {
        let z = if three { i16_at(b, at + 4) } else { u16_at(b, at + 4) as i32 };
        (i16_at(b, at), i16_at(b, at + 2), z, u32_at(b, at + 6), i32::from(b[at + 10]), i32::from(b[at + 11]))
    }

    /// A model-space point through MATRIX into view space, 16.16.
    fn transform(&self, x: i32, y: i32, z: i32) -> (i64, i64, i64) {
        let m = &self.matrix;
        let p = |row: usize| m[4 * row] * x as i64 + m[4 * row + 1] * y as i64 + m[4 * row + 2] * z as i64 + m[4 * row + 3];
        (p(0), p(1), p(2))
    }

    /// A view-space point through VIEW, or none if it is nearer than
    /// z = 1 or lands too far off the surface.
    fn project_view(&self, vx: i64, vy: i64, vz: i64) -> Option<(i32, i32, i32)> {
        if vz < NEAR {
            return None;
        }
        let (cx, cy, focal) = self.view;
        let percent = i64::from(self.percent);
        let sx = (cx * percent + focal * percent * vx / vz).div_euclid(100);
        let sy = (cy * percent - focal * percent * vy / vz).div_euclid(100);
        let depth = (vz >> 12).clamp(0, 0xfffe);
        let fits = |v: i64| (-0x4000 * percent / 100..=0x4000 * percent / 100).contains(&v);
        (fits(sx) && fits(sy)).then_some((sx as i32, sy as i32, depth as i32))
    }

    /// A view-space vertex on the surface, weighted for perspective if
    /// RASTER asks; none if VIEW cannot place it.
    fn place(&self, v: ViewVertex) -> Option<Vertex> {
        let (x, y, z) = self.project_view(v.x, v.y, v.z)?;
        let q = if self.raster & RASTER_PERSPECTIVE != 0 { PERSPECTIVE_ONE / v.z } else { 1 };
        Some(Vertex { x, y, z, color: v.color, u: v.u, v: v.v, q })
    }
}

/// The point where the edge from `a` (nearer than z = 1) to `b` (not)
/// crosses z = 1, its attributes mixed in view space.
fn crossing(a: ViewVertex, b: ViewVertex) -> ViewVertex {
    let (num, den) = (i128::from(NEAR - a.z), i128::from(b.z - a.z));
    let lerp = |p: i64, q: i64| (i128::from(p) + (i128::from(q) - i128::from(p)) * num / den) as i64;
    let channel = |shift: u32| (lerp(i64::from((a.color >> shift) & 0xff), i64::from((b.color >> shift) & 0xff)) as u32) << shift;
    ViewVertex {
        x: lerp(a.x, b.x),
        y: lerp(a.y, b.y),
        z: NEAR,
        color: channel(24) | channel(16) | channel(8) | channel(0),
        u: lerp(i64::from(a.u), i64::from(b.u)) as i32,
        v: lerp(i64::from(a.v), i64::from(b.v)) as i32,
    }
}

/// The part of a view-space triangle at z >= 1: a polygon of up to four
/// vertices in order, and how many it has (fewer than 3: nothing).
fn clip_near(v: [ViewVertex; 3]) -> ([ViewVertex; 4], usize) {
    let mut out = [v[0]; 4];
    let mut n = 0;
    for i in 0..3 {
        let (a, b) = (v[i], v[(i + 1) % 3]);
        if a.z >= NEAR {
            out[n] = a;
            n += 1;
        }
        if (a.z >= NEAR) != (b.z >= NEAR) {
            out[n] = if a.z < NEAR { crossing(a, b) } else { crossing(b, a) };
            n += 1;
        }
    }
    (out, n)
}

impl Canvas<'_, '_> {
    /// Fill the triangle `v` with its attributes interpolated, depth
    /// tested if the scene asks, shaded by the scene's program if it has
    /// one. Pixel centres are sampled; edges shared by two triangles may
    /// be drawn by both.
    fn triangle(&mut self, scene: &mut Scene<'_, '_>, v: [Vertex; 3]) {
        let Some(walk) = Walk::of(&v, i64::from(self.pixels.2 - self.pixels.0)) else { return };
        let (cx0, cy0, cx1, cy1) = self.pixels;
        let x0 = v.iter().map(|p| p.x).min().unwrap_or(0).max(cx0);
        let y0 = v.iter().map(|p| p.y).min().unwrap_or(0).max(cy0);
        let x1 = (v.iter().map(|p| p.x).max().unwrap_or(0) + 1).min(cx1);
        let y1 = (v.iter().map(|p| p.y).max().unwrap_or(0) + 1).min(cy1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let cost = (x1 - x0) as u64 * (y1 - y0) as u64 * (scene.shader.len() as u64 / 4 + 1);
        if cost > scene.budget {
            scene.skipped += 1;
            return;
        }
        scene.budget -= cost;
        let (texels, sizes) = (&scene.textures, &scene.sizes);
        let textures: [wolfir::Texture<'_>; wolfir::TEXTURES] = core::array::from_fn(|slot| {
            let (width, height) = sizes[slot];
            wolfir::Texture { width, height, texels: &texels[slot][..width * height] }
        });
        let width = self.row;
        let blending = scene.raster & RASTER_BLEND != 0;
        let used = if !scene.shader.is_empty() { MIXED } else if blending { ALPHA + 1 } else { ALPHA };
        let mut touched = false;
        for y in y0..y1 {
            let Some((from, to)) = walk.row(y, x0, x1) else { continue };
            let mut mix = walk.begin(from, y, used);
            for x in from..to {
                if x != from {
                    mix.next(&walk);
                }
                let z = mix.get(&walk, Z).clamp(0, 0xfffe);
                let at = y as usize * width + x as usize;
                if scene.testing {
                    if let Some(depth) = scene.depth.as_deref_mut() {
                        if z as u16 >= depth[at] {
                            continue;
                        }
                        // A blended pixel shows what is behind it, so it
                        // must not hide what is drawn there later.
                        if !blending {
                            depth[at] = z as u16;
                        }
                    }
                }
                let (r, g, b) = (mix.get(&walk, RED_AT), mix.get(&walk, GREEN_AT), mix.get(&walk, BLUE_AT));
                let color = if scene.shader.is_empty() {
                    (r as u32) << 16 | (g as u32) << 8 | b as u32
                } else {
                    let mut inputs = [0; wolfir::INPUTS];
                    for (input, value) in [
                        (wolfir::IN_R, r), (wolfir::IN_G, g), (wolfir::IN_B, b), (wolfir::IN_A, 255),
                        (wolfir::IN_U, mix.get(&walk, U)), (wolfir::IN_V, mix.get(&walk, V)),
                        (wolfir::IN_X, x), (wolfir::IN_Y, y), (wolfir::IN_Z, z),
                    ] {
                        inputs[usize::from(input)] = value;
                    }
                    let fragment = wolfir::Fragment { inputs };
                    wolfir::run(scene.shader, &fragment, &textures)
                };
                self.surface.pixels[at] = if blending {
                    let alpha = mix.get(&walk, ALPHA).clamp(0, 255) as u32;
                    blend(alpha << 24 | color, self.surface.pixels[at])
                } else {
                    0xff00_0000 | color
                };
                touched = true;
            }
        }
        if touched {
            self.touch(x0, y0, x1, y1);
        }
    }
}

/// What a triangle's corners say, mixed for each of its pixels. The first
/// four always are, the next only to blend, the last only for a program.
const Z: usize = 0;
const RED_AT: usize = 1;
const GREEN_AT: usize = 2;
const BLUE_AT: usize = 3;
const ALPHA: usize = 4;
const U: usize = 5;
const V: usize = 6;
const MIXED: usize = 7;

/// Bits behind the point of an attribute carried along a row. Begun and
/// gained rounded down, after n pixels it is less than n + 1 of them too
/// small. `LONGEST_ROW` of them are added first, so it is never too small,
/// and too large by less than the smallest part of one a quotient can be
/// short of the next whole number: one over `twice`.
const FRACTION: u32 = 46;
const LONGEST_ROW: i64 = 1 << 13;

/// A triangle, ready to be walked along its rows.
///
/// A corner's weight at a pixel is the edge function of the other two, and
/// an attribute is the corners' own by those weights, over their sum. All of
/// these change evenly along a row, so none is worked out anew: where the
/// corners weigh the same a pixel takes an addition for each attribute, in
/// perspective a division for all of them. Both give the quotient itself,
/// rounded down, and not one near it.
struct Walk {
    v: [Vertex; 3],
    /// Twice the area in doubled coordinates, which put pixel centres on
    /// whole numbers. More than 0.
    twice: i64,
    /// 1, or -1 for corners the other way round.
    turn: i64,
    /// What each weight gains from one pixel to the next.
    gain: [i64; 3],
    attributes: [[i64; 3]; MIXED],
    /// The corners weigh the same, and `FRACTION` is fine enough.
    even: bool,
    /// What each attribute gains then, rounded down.
    steps: [i64; MIXED],
    /// The same in perspective, times the sum of the weights, and what that
    /// gains.
    gains: ([i128; MIXED], i128),
}

fn edge(a: Vertex, b: Vertex, px: i64, py: i64) -> i64 {
    (2 * (b.x - a.x) as i64) * (py - 2 * a.y as i64) - (2 * (b.y - a.y) as i64) * (px - 2 * a.x as i64)
}

/// The attributes at one pixel of a row, the first `used` of them.
struct Mix {
    used: usize,
    /// Each attribute, with `FRACTION` bits behind the point.
    even: [i64; MIXED],
    /// In perspective, each attribute times the sum of the weights, and it.
    sums: [i128; MIXED],
    total: i128,
    /// 2^63 over the sum's 32 highest bits, and how many are below them.
    inverse: (u64, u32),
}

impl Walk {
    /// None for a triangle without an inside. `row` pixels at most are
    /// walked at once.
    fn of(v: &[Vertex; 3], row: i64) -> Option<Self> {
        let v = *v;
        let signed = edge(v[0], v[1], 2 * v[2].x as i64, 2 * v[2].y as i64);
        if signed == 0 {
            return None;
        }
        let (twice, turn) = (signed.abs(), signed.signum());
        let gain = [(1, 2), (2, 0), (0, 1)].map(|(a, b): (usize, usize)| -4 * turn * (v[b].y - v[a].y) as i64);
        let channel = |shift: u32| v.map(|p| ((p.color >> shift) & 0xff) as i64);
        let attributes = [
            v.map(|p| p.z.into()), channel(16), channel(8), channel(0), channel(24), v.map(|p| p.u.into()), v.map(|p| p.v.into()),
        ];
        let even = v[0].q == v[1].q && v[1].q == v[2].q && twice < (1 << FRACTION) / LONGEST_ROW && row < LONGEST_ROW;
        let mut walk = Self { v, twice, turn, gain, attributes, even, steps: [0; MIXED], gains: ([0; MIXED], 0) };
        if even {
            walk.steps = attributes.map(|a| walk.fraction(a, gain));
        } else {
            walk.gains = walk.weighed(gain);
        }
        Some(walk)
    }

    fn weights(&self, x: i32, y: i32) -> [i64; 3] {
        let (v, px, py) = (&self.v, 2 * x as i64 + 1, 2 * y as i64 + 1);
        [edge(v[1], v[2], px, py), edge(v[2], v[0], px, py), edge(v[0], v[1], px, py)].map(|e| e * self.turn)
    }

    /// The pixels from `x0` to before `x1` whose centres are inside, from
    /// the first to behind the last: where no weight is below 0.
    fn row(&self, y: i32, x0: i32, x1: i32) -> Option<(i32, i32)> {
        let (mut from, mut to) = (0, i64::from(x1 - x0));
        for (weight, gain) in self.weights(x0, y).into_iter().zip(self.gain) {
            if gain > 0 {
                from = from.max(-(weight.div_euclid(gain)));
            } else if gain < 0 {
                to = to.min(weight.div_euclid(-gain) + 1);
            } else if weight < 0 {
                return None;
            }
        }
        (from < to).then(|| (x0 + from as i32, x0 + to as i32))
    }

    fn begin(&self, x: i32, y: i32, used: usize) -> Mix {
        let w = self.weights(x, y);
        let mut mix = Mix { used, even: [0; MIXED], sums: [0; MIXED], total: 0, inverse: (0, 0) };
        if self.even {
            for (at, a) in mix.even.iter_mut().zip(self.attributes).take(used) {
                *at = self.fraction(a, w) + LONGEST_ROW;
            }
        } else {
            (mix.sums, mix.total) = self.weighed(w);
            mix.invert();
        }
        mix
    }

    /// An attribute by these weights, rounded down.
    fn fraction(&self, a: [i64; 3], w: [i64; 3]) -> i64 {
        let sum = a[0] * w[0] + a[1] * w[1] + a[2] * w[2];
        let whole = sum.div_euclid(self.twice);
        // Below 2^(33 + 46).
        let rest = (u128::from(sum.rem_euclid(self.twice) as u64) << FRACTION) / u128::from(self.twice as u64);
        (whole << FRACTION) + rest as i64
    }

    /// The attributes by these weights and the corners' own, and the sum of
    /// those.
    fn weighed(&self, w: [i64; 3]) -> ([i128; MIXED], i128) {
        let p = [0, 1, 2].map(|n| i128::from(w[n]) * i128::from(self.v[n].q));
        (self.attributes.map(|a| i128::from(a[0]) * p[0] + i128::from(a[1]) * p[1] + i128::from(a[2]) * p[2]), p[0] + p[1] + p[2])
    }
}

impl Mix {
    /// Go to the next pixel of the row.
    #[inline(always)]
    fn next(&mut self, walk: &Walk) {
        if walk.even {
            for (value, step) in self.even.iter_mut().zip(&walk.steps).take(self.used) {
                *value += step;
            }
        } else {
            for (sum, gained) in self.sums.iter_mut().zip(&walk.gains.0).take(self.used) {
                *sum += gained;
            }
            self.total += walk.gains.1;
            self.invert();
        }
    }

    fn invert(&mut self) {
        // More than 0 inside a triangle, where no weight is below it.
        let below = (128 - self.total.leading_zeros()).saturating_sub(32);
        self.inverse = ((1 << 63) / ((self.total >> below) as u64).max(1), below);
    }

    #[inline(always)]
    fn get(&self, walk: &Walk, n: usize) -> i32 {
        if walk.even {
            return (self.even[n] >> FRACTION) as i32;
        }
        // An attribute has 16 bits and this 30 right ones, so it is less
        // than 2^-13 from the quotient: whole numbers nearer than that are
        // the only ones to be in doubt of.
        let (inverse, below) = self.inverse;
        let close = ((self.sums[n] >> below) as u64 as u128) * u128::from(inverse);
        let near = (close >> 63) as i64;
        if !matches!((close >> 50) as u32 & 0x1fff, 0 | 0x1fff) {
            return near as i32;
        }
        let rest = self.sums[n] - i128::from(near) * self.total;
        (near + i64::from(rest >= self.total) - i64::from(rest < 0)) as i32
    }
}

impl Canvas<'_, '_> {
    /// The first pixel of unit `at`.
    fn pixel(&self, at: i32) -> i32 {
        -(-i64::from(at) * i64::from(self.surface.percent)).div_euclid(100) as i32
    }

    /// The pixels of `size` units from `at`; one at least, so that none is
    /// lost where units are smaller than pixels.
    fn span(&self, at: i32, size: i32) -> (i32, i32) {
        let from = self.pixel(at);
        (from, if size == 0 { from } else { self.pixel(at + size).max(from + 1) })
    }

    /// Draw only in these units from here on.
    fn set_clip(&mut self, (x0, y0, x1, y1): (i32, i32, i32, i32)) {
        self.clip = (x0, y0, x1, y1);
        self.pixels = (self.pixel(x0), self.pixel(y0), self.pixel(x1), self.pixel(y1));
    }

    /// Fill the part of the rectangle inside the clip.
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        let ((x0, x1), (y0, y1)) = (self.span(x, w), self.span(y, h));
        self.fill_pixels(x0, y0, x1, y1, color);
    }

    fn fill_pixels(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        self.each_row((x0, y0, x1, y1), |_, _, pixels| match color >> 24 {
            255 => pixels.fill(color),
            _ => pixels.iter_mut().for_each(|px| *px = blend(color, *px)),
        });
    }

    /// Give `each` the pixels of a part of the surface that are inside the
    /// clip, row by row: how far from the part's corner they begin, and them.
    fn each_row(&mut self, part: (i32, i32, i32, i32), mut each: impl FnMut(i32, i32, &mut [u32])) {
        let (cx0, cy0, cx1, cy1) = self.pixels;
        let (x0, y0) = (part.0.max(cx0), part.1.max(cy0));
        let (x1, y1) = (part.2.min(cx1), part.3.min(cy1));
        if x0 >= x1 || y0 >= y1 || !self.pay(x0, y0, x1, y1) {
            return;
        }
        for row in y0..y1 {
            let line = row as usize * self.row;
            each(x0 - part.0, row - part.1, &mut self.surface.pixels[line + x0 as usize..line + x1 as usize]);
        }
        self.touch(x0, y0, x1, y1);
    }

    /// Whether the list may write so many pixels more.
    fn pay(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) -> bool {
        let cost = (x1 - x0) as u64 * (y1 - y0) as u64;
        match self.left.checked_sub(cost) {
            Some(left) => {
                self.left = left;
                true
            }
            None => {
                self.skipped += 1;
                false
            }
        }
    }

    fn touch(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        let rect = Rect { x: x0 as u32, y: y0 as u32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 };
        self.damage = Some(self.damage.map_or(rect, |d| d.union(rect)));
    }

    /// A line as wide as a unit from the first unit through the last. Every
    /// step goes on by a pixel along it, so none is drawn twice.
    fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        let thick = (i32::from(self.surface.percent) / 100).max(1);
        let along = (x1 - x0).abs() >= (y1 - y0).abs();
        let (pen_w, pen_h) = if along { (1, thick) } else { (thick, 1) };
        // Along the line it reaches to the far side of both its units.
        let ends = |a: i32, b: i32, along: bool| {
            let (from, to) = (self.pixel(a), self.pixel(b));
            match (along, a <= b) {
                (false, _) => (from, to),
                (true, true) => (from, to + thick - 1),
                (true, false) => (from + thick - 1, to),
            }
        };
        let ((x0, x1), (y0, y1)) = (ends(x0, x1, along), ends(y0, y1, !along));
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let (mut x, mut y, mut err) = (x0, y0, dx + dy);
        loop {
            self.fill_pixels(x, y, x + pen_w, y + pen_h, color);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// A line of text, set as it is everywhere on the desktop: designs of
    /// WolfOS's own, fonts for every other script, from right to left where
    /// it is read so.
    fn text(&mut self, x: i32, y: i32, color: u32, scale: i32, text: &str, glyphs: &mut Glyphs<'_>) {
        let (cx0, cy0, cx1, cy1) = self.clip;
        let (width, height) = self.surface.size();
        let mut line = [0u8; 255];
        let mut len = 0;
        for (to, byte) in line.iter_mut().zip(text.bytes().filter(|&byte| byte != b'\n')) {
            *to = byte;
            len += 1;
        }
        let units = (self.surface.width, self.surface.height);
        let Some(view) = Viewport::whole(units, self.surface.percent, 1 << 14) else { return };
        let area = Area { x: 0, y: 0, width, height };
        let Some(mut painter) = Painter::new(self.surface.pixels, Map::new(view, 0, 0), area, glyphs) else { return };
        painter.enter(cx0, cy0, (cx1 - cx0) as u32, (cy1 - cy0) as u32);
        painter.start_at(x, y);
        painter.zoom(100 * scale as u16);
        painter.strength((color >> 24) as u8);
        let cells = text_line::text(&mut painter, 0, 0, &line[..len], usize::MAX, (color | 0xff00_0000, 0));
        // An italic or a mark may reach past its cell.
        let (cell_w, cell_h) = (terminal_render::CELL_W as i32 * scale, terminal_render::CELL_H as i32 * scale);
        let ((x0, _), (y0, y1)) = (self.span(x - cell_w, 1), self.span(y, cell_h));
        let x1 = self.pixel(x + (cells as i32 + 1) * cell_w);
        let (cx0, cy0, cx1, cy1) = self.pixels;
        let (x0, y0, x1, y1) = (x0.max(cx0), y0.max(cy0), x1.min(cx1), y1.min(cy1));
        if cells != 0 && x0 < x1 && y0 < y1 {
            self.touch(x0, y0, x1, y1);
        }
    }

    /// Draw the part of an image, `row` texels to a row, from (`x`, `y`) of
    /// `w` x `h` over `to`, in units, blended. A pixel that shows parts of
    /// several gets their average.
    fn stretch(&mut self, texel: impl Fn(usize) -> u32, row: usize, (sx, sy, w, h): (u32, u32, u32, u32), to: (i32, i32, i32, i32)) {
        let ((x0, x1), (y0, y1)) = (self.span(to.0, to.2), self.span(to.1, to.3));
        // Texels to a pixel, in 65536ths.
        let step = |texels: u32, pixels: i32| (u64::from(texels) << 16) / pixels as u64;
        let (across, down) = (step(w, x1 - x0), step(h, y1 - y0));
        // The texels a pixel shows, and how much of the first and the last.
        let shows = |at: usize, step: u64, count: u32| {
            let from = at as u64 * step;
            let to = (from + step).min(u64::from(count) << 16).max(from + 1);
            (from, to)
        };
        self.each_row((x0, y0, x1, y1), |left, top, pixels| {
            let (y0, y1) = shows(top as usize, down, h);
            let line = |y: u64| (sy as usize + y as usize) * row + sx as usize;
            let single = y0 >> 16 == (y1 - 1) >> 16;
            for (n, px) in pixels.iter_mut().enumerate() {
                let (x0, x1) = shows(left as usize + n, across, w);
                let color = if single && x0 >> 16 == (x1 - 1) >> 16 {
                    texel(line(y0 >> 16) + (x0 >> 16) as usize)
                } else {
                    average(|x, y| texel(line(y) + x as usize), (x0, x1), (y0, y1))
                };
                *px = blend(color, *px);
            }
        });
    }
}

/// The average of straight-alpha texels over a part given in 65536ths: each
/// counts by how much of it there is and by its alpha.
fn average(texel: impl Fn(u64, u64) -> u32, (x0, x1): (u64, u64), (y0, y1): (u64, u64)) -> u32 {
    let share = |n: u64, from: u64, to: u64| (to.min((n + 1) << 16) - from.max(n << 16)) >> 4;
    let (mut sums, mut alphas, mut all) = ([0u64; 3], 0u64, 0u64);
    for y in y0 >> 16..=(y1 - 1) >> 16 {
        let down = share(y, y0, y1);
        for x in x0 >> 16..=(x1 - 1) >> 16 {
            let color = texel(x, y);
            let weight = down * share(x, x0, x1);
            let seen = weight * u64::from(color >> 24);
            all += weight;
            alphas += seen;
            for (sum, shift) in sums.iter_mut().zip([16, 8, 0]) {
                *sum += seen * u64::from(color >> shift & 0xff);
            }
        }
    }
    if alphas == 0 {
        return 0;
    }
    let [r, g, b] = sums.map(|sum| ((sum + alphas / 2) / alphas) as u32);
    ((alphas + all / 2) / all) as u32 * 0x100_0000 | r << 16 | g << 8 | b
}

/// Every IMAGE and STRETCH in `list` names an image in `images` and a part inside it;
/// otherwise where the first one that does not is.
fn check_images(list: &[u8], images: &dyn Images) -> Result<(), Error> {
    let mut at = 0;
    while at < list.len() {
        let n = length(list, at)?;
        if matches!(list[at], IMAGE | STRETCH) {
            let b = &list[at..at + n];
            let (sx, sy, w, h) = (u16_at(b, 5), u16_at(b, 7), u16_at(b, 9), u16_at(b, 11));
            match images.image(u32_at(b, 1)) {
                Some((iw, ih, pixels))
                    if sx + w <= iw && sy + h <= ih && pixels.len() >= (iw * ih) as usize => {}
                _ => return Err(Error::Operand { at }),
            }
        }
        at += n;
    }
    Ok(())
}

/// Run a checked list on `surface`, with `depth`: a buffer at least as
/// large as the surface whose contents last only for this list, or none
/// (DEPTH then has no effect), and `images`: the ones its IMAGE commands
/// may draw from; text is set with `glyphs`. Nothing changes if the list
/// fails the check.
pub fn run_with(
    list: &[u8],
    surface: &mut Surface<'_>,
    depth: Option<&mut [u16]>,
    images: &dyn Images,
    glyphs: &mut Glyphs<'_>,
) -> Result<Drawn, Error> {
    let commands = check(list)?;
    check_images(list, images)?;
    let size = surface.size();
    let pixels = size.0 as usize * size.1 as usize;
    if surface.pixels.len() < pixels {
        return Err(Error::TooLong);
    }
    let mut scene = Scene {
        depth: depth.filter(|d| d.len() >= pixels),
        testing: false,
        textures: [[0; MAX_TEXTURE * MAX_TEXTURE]; wolfir::TEXTURES],
        sizes: [(0, 0); wolfir::TEXTURES],
        shader: &[],
        matrix: [1 << 16, 0, 0, 0, 0, 1 << 16, 0, 0, 0, 0, 1 << 16, 0],
        view: (0, 0, 1),
        // As many triangles as at 100 percent, up to twice the size each way.
        budget: FRAGMENT_BUDGET * u64::from(surface.percent).pow(2).clamp(100 * 100, 200 * 200) / (100 * 100),
        skipped: 0,
        raster: 0,
        percent: surface.percent,
    };
    let (whole, percent) = ((0, 0, surface.width as i32, surface.height as i32), surface.percent);
    let mut canvas = Canvas {
        surface, row: size.0 as usize, clip: whole, pixels: (0, 0, size.0 as i32, size.1 as i32),
        damage: None, left: PIXEL_BUDGET, skipped: 0,
    };
    let mut at = 0;
    while at < list.len() {
        let n = length(list, at)?;
        let b = &list[at..at + n];
        match b[0] {
            CLEAR => {
                let (x0, y0, x1, y1) = canvas.clip;
                canvas.fill(x0, y0, x1 - x0, y1 - y0, u32_at(b, 1) | 0xff00_0000);
            }
            RECT => canvas.fill(i16_at(b, 1), i16_at(b, 3), u16_at(b, 5) as i32, u16_at(b, 7) as i32, u32_at(b, 9)),
            LINE => canvas.line(i16_at(b, 1), i16_at(b, 3), i16_at(b, 5), i16_at(b, 7), u32_at(b, 9)),
            TEXT => {
                let text = core::str::from_utf8(&b[11..]).unwrap_or("");
                canvas.text(i16_at(b, 1), i16_at(b, 3), u32_at(b, 5), i32::from(b[9]), text, glyphs);
            }
            BITMAP => {
                let (x, y, w, h) = (i16_at(b, 1), i16_at(b, 3), u32::from(b[5]), u32::from(b[6]));
                if w != 0 && h != 0 {
                    canvas.stretch(|at| u32_at(b, 7 + 4 * at), w as usize, (0, 0, w, h), (x, y, w as i32, h as i32));
                }
            }
            IMAGE | STRETCH => {
                let (sx, sy, w, h) = (u16_at(b, 5), u16_at(b, 7), u16_at(b, 9), u16_at(b, 11));
                let (x, y) = (i16_at(b, 13), i16_at(b, 15));
                let (dw, dh) = if b[0] == IMAGE { (w, h) } else { (u16_at(b, 17), u16_at(b, 19)) };
                if let Some((iw, _, pixels)) = images.image(u32_at(b, 1)) {
                    canvas.stretch(|at| pixels[at], iw as usize, (sx, sy, w, h), (x, y, dw as i32, dh as i32));
                }
            }
            DEPTH => {
                scene.testing = b[1] == 1;
                if let (true, Some(depth)) = (scene.testing, scene.depth.as_deref_mut()) {
                    depth[..pixels].fill(0xffff);
                }
            }
            TRIANGLE => {
                let v = core::array::from_fn(|i| {
                    let (x, y, z, color, u, tv) = Scene::vertex(b, 1 + 12 * i, false);
                    Vertex { x: canvas.pixel(x), y: canvas.pixel(y), z, color, u, v: tv, q: 1 }
                });
                canvas.triangle(&mut scene, v);
            }
            TRIANGLE3D => {
                let view: [ViewVertex; 3] = core::array::from_fn(|i| {
                    let (x, y, z, color, u, tv) = Scene::vertex(b, 1 + 12 * i, true);
                    let (x, y, z) = scene.transform(x, y, z);
                    ViewVertex { x, y, z, color, u, v: tv }
                });
                // Without RASTER_CLIP a vertex nearer than z = 1 skips the
                // whole triangle, as in ADR-0359.
                let (polygon, corners) = if scene.raster & RASTER_CLIP != 0 {
                    clip_near(view)
                } else {
                    ([view[0], view[1], view[2], view[2]], 3)
                };
                if corners < 3 {
                    scene.skipped += 1;
                }
                for k in 1..corners.saturating_sub(1) {
                    match [polygon[0], polygon[k], polygon[k + 1]].map(|p| scene.place(p)) {
                        [Some(a), Some(b), Some(c)] => canvas.triangle(&mut scene, [a, b, c]),
                        _ => scene.skipped += 1,
                    }
                }
            }
            RASTER => scene.raster = b[1],
            TEXTURE => {
                let (slot, w, h) = (usize::from(b[1]), usize::from(b[2]), usize::from(b[3]));
                for (texel, px) in scene.textures[slot].iter_mut().zip(b[4..].chunks_exact(4)) {
                    *texel = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                }
                scene.sizes[slot] = (w, h);
            }
            SHADER => scene.shader = &list[at + 2..at + n],
            MATRIX => {
                for (i, m) in scene.matrix.iter_mut().enumerate() {
                    *m = u32_at(b, 1 + 4 * i) as i32 as i64;
                }
            }
            VIEW => scene.view = (i16_at(b, 1) as i64, i16_at(b, 3) as i64, u16_at(b, 5) as i64),
            _ => {
                // CLIP: within the surface; an empty one means all of it.
                let (x, y, w, h) = (i16_at(b, 1), i16_at(b, 3), u16_at(b, 5) as i32, u16_at(b, 7) as i32);
                canvas.set_clip(if w == 0 || h == 0 {
                    whole
                } else {
                    let (x0, y0) = (x.clamp(0, whole.2), y.clamp(0, whole.3));
                    (x0, y0, (x + w).clamp(x0, whole.2), (y + h).clamp(y0, whole.3))
                });
            }
        }
        at += n;
    }
    // The units that show any of the pixels.
    let (first, last) = (|at: u32| at * 100 / u32::from(percent), |at: u32| (at * 100 - 1) / u32::from(percent) + 1);
    let damage = canvas.damage.map(|d| {
        let (x, y) = (first(d.x), first(d.y));
        Rect { x, y, w: last(d.x + d.w).min(whole.2 as u32) - x, h: last(d.y + d.h).min(whole.3 as u32) - y }
    });
    Ok(Drawn { commands, damage, skipped: scene.skipped + canvas.skipped })
}

/// Builds command lists, for the tests; programs build theirs with the
/// SDK's macros (`user/sdk/wolfgfx.inc`).
#[cfg(test)]
pub struct List<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

#[cfg(test)]
impl<const N: usize> List<N> {
    pub const fn new() -> Self {
        Self { bytes: [0; N], len: 0 }
    }

    fn put(&mut self, part: &[u8]) -> &mut Self {
        let end = (self.len + part.len()).min(N);
        self.bytes[self.len..end].copy_from_slice(&part[..end - self.len]);
        self.len = end;
        self
    }

    pub fn clear(&mut self, color: u32) -> &mut Self {
        self.put(&[CLEAR]).put(&color.to_le_bytes())
    }

    pub fn rect(&mut self, x: i16, y: i16, w: u16, h: u16, color: u32) -> &mut Self {
        self.put(&[RECT]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&w.to_le_bytes()).put(&h.to_le_bytes());
        self.put(&color.to_le_bytes())
    }

    pub fn line(&mut self, x0: i16, y0: i16, x1: i16, y1: i16, color: u32) -> &mut Self {
        self.put(&[LINE]).put(&x0.to_le_bytes()).put(&y0.to_le_bytes()).put(&x1.to_le_bytes()).put(&y1.to_le_bytes());
        self.put(&color.to_le_bytes())
    }

    pub fn text(&mut self, x: i16, y: i16, color: u32, scale: u8, text: &str) -> &mut Self {
        let len = text.len().min(255);
        self.put(&[TEXT]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&color.to_le_bytes());
        self.put(&[scale, len as u8]).put(&text.as_bytes()[..len])
    }

    pub fn clip(&mut self, x: i16, y: i16, w: u16, h: u16) -> &mut Self {
        self.put(&[CLIP]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&w.to_le_bytes()).put(&h.to_le_bytes())
    }

    pub fn bitmap(&mut self, x: i16, y: i16, w: u8, h: u8, colors: &[u32]) -> &mut Self {
        self.put(&[BITMAP]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&[w, h]);
        for color in colors.iter().take(usize::from(w) * usize::from(h)) {
            self.put(&color.to_le_bytes());
        }
        self
    }

    pub fn depth(&mut self, on: bool) -> &mut Self {
        self.put(&[DEPTH, u8::from(on)])
    }

    /// TRIANGLE (or TRIANGLE3D with `three`): (x, y, z, colour, u, v) each.
    pub fn triangle(&mut self, three: bool, v: [(i16, i16, i16, u32, u8, u8); 3]) -> &mut Self {
        self.put(&[if three { TRIANGLE3D } else { TRIANGLE }]);
        for (x, y, z, color, u, tv) in v {
            self.put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&z.to_le_bytes()).put(&color.to_le_bytes());
            self.put(&[u, tv]);
        }
        self
    }

    pub fn texture(&mut self, slot: u8, w: u8, h: u8, colors: &[u32]) -> &mut Self {
        self.put(&[TEXTURE, slot, w, h]);
        for color in colors {
            self.put(&color.to_le_bytes());
        }
        self
    }

    pub fn shader(&mut self, program: &[u8]) -> &mut Self {
        self.put(&[SHADER, (program.len() / 4) as u8]).put(program)
    }

    pub fn matrix(&mut self, m: [i32; 12]) -> &mut Self {
        self.put(&[MATRIX]);
        for v in m {
            self.put(&v.to_le_bytes());
        }
        self
    }

    pub fn view(&mut self, cx: i16, cy: i16, focal: u16) -> &mut Self {
        self.put(&[VIEW]).put(&cx.to_le_bytes()).put(&cy.to_le_bytes()).put(&focal.to_le_bytes())
    }

    pub fn raster(&mut self, flags: u8) -> &mut Self {
        self.put(&[RASTER, flags])
    }

    /// Draw `part` (sx, sy, w, h) of image `id` with its corner at `at`.
    pub fn stretch(&mut self, id: u32, part: (u16, u16, u16, u16), at: (i16, i16), over: (u16, u16)) -> &mut Self {
        let from = self.len;
        self.image(id, part, at).put(&over.0.to_le_bytes()).put(&over.1.to_le_bytes());
        self.bytes[from] = STRETCH;
        self
    }

    pub fn image(&mut self, id: u32, part: (u16, u16, u16, u16), at: (i16, i16)) -> &mut Self {
        self.put(&[IMAGE]).put(&id.to_le_bytes());
        for value in [part.0, part.1, part.2, part.3] {
            self.put(&value.to_le_bytes());
        }
        self.put(&at.0.to_le_bytes()).put(&at.1.to_le_bytes())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program with no images: every IMAGE refers to nothing.
    struct NoImages;

    impl Images for NoImages {
        fn image(&self, _: u32) -> Option<(u32, u32, &[u32])> {
            None
        }
    }

    /// The lists here name no images unless they say so.
    fn run(list: &[u8], surface: &mut Surface<'_>, depth: Option<&mut [u16]>) -> Result<Drawn, Error> {
        run_with(list, surface, depth, &NoImages, &mut glyphs())
    }

    /// Where shapes are smoothed, for as long as a test runs.
    fn glyphs() -> Glyphs<'static> {
        use wolfos_model::paint::{SAMPLES, SLOTS};
        Glyphs::new(vec![None; SLOTS].leak(), vec![0; SAMPLES].leak(), vec![0; 1 << 16].leak())
    }

    const W: u32 = 40;
    const H: u32 = 30;

    fn surface(pixels: &mut Vec<u32>) -> Surface<'_> {
        Surface { pixels, width: W, height: H, percent: 100 }
    }

    fn at(pixels: &[u32], x: u32, y: u32) -> u32 {
        pixels[(y * W + x) as usize]
    }

    #[test]
    fn clear_rect_and_blend() {
        let mut pixels = vec![0u32; (W * H) as usize];
        let mut list = List::<256>::new();
        list.clear(0x00_10_20_30).rect(5, 5, 10, 4, 0xff_ff_00_00).rect(10, 6, 10, 10, 0x80_00_00_ff);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(drawn.commands, 3);
        assert_eq!(drawn.damage, Some(Rect { x: 0, y: 0, w: W, h: H }));
        // CLEAR is always opaque; RECT replaces; half alpha blends.
        assert_eq!(at(&pixels, 0, 0), 0xff10_2030);
        assert_eq!(at(&pixels, 6, 6), 0xffff_0000);
        assert_eq!(at(&pixels, 12, 7), blend(0x8000_00ff, 0xffff_0000));
        assert_eq!(blend(0x8000_00ff, 0xffff_0000), 0xff7f_0080);
        assert!(pixels.iter().all(|p| p >> 24 == 0xff));
    }

    /// Image 7: 4 x 3, each pixel its own colour, the last row half clear.
    struct Gallery([u32; 12]);

    impl Images for Gallery {
        fn image(&self, id: u32) -> Option<(u32, u32, &[u32])> {
            (id == 7).then_some((4, 3, &self.0[..]))
        }
    }

    fn gallery() -> Gallery {
        Gallery(core::array::from_fn(|i| if i < 8 { 0xff00_0000 | i as u32 } else { 0x8000_00ff }))
    }

    #[test]
    fn images_draw_the_part_asked_for_blended_and_clipped() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        list.image(7, (1, 0, 3, 3), (10, 5)).image(7, (0, 1, 4, 2), (W as i16 - 2, -1)).image(7, (0, 0, 4, 1), (0, 0));
        let drawn = run_with(list.as_bytes(), &mut surface(&mut pixels), None, &gallery(), &mut glyphs()).unwrap();
        assert_eq!(drawn.commands, 3);
        // Rows 0 and 1 come over as they are; row 2 blends at half alpha.
        assert_eq!([at(&pixels, 10, 5), at(&pixels, 12, 5), at(&pixels, 10, 6)], [0xff00_0001, 0xff00_0003, 0xff00_0005]);
        assert_eq!(at(&pixels, 11, 7), blend(0x8000_00ff, 0xff00_0000));
        // Off the top and the right edge, only what lies on the surface.
        assert_eq!(at(&pixels, W - 1, 0), blend(0x8000_00ff, 0xff00_0000));
        assert_eq!(at(&pixels, W - 1, 1), 0xff00_0000);
        assert_eq!(at(&pixels, 3, 0), 0xff00_0003);
        assert_eq!(drawn.damage, Some(Rect { x: 0, y: 0, w: W, h: 8 }));
    }

    #[test]
    fn a_list_naming_an_image_it_does_not_have_draws_nothing() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let images = gallery();
        for (id, sx, sy, w, h) in [(8, 0, 0, 1, 1), (7, 1, 0, 4, 1), (7, 0, 3, 1, 1), (7, 3, 2, 1, 2)] {
            let mut list = List::<256>::new();
            list.clear(0xff12_3456).image(id, (sx, sy, w, h), (0, 0));
            assert_eq!(run_with(list.as_bytes(), &mut surface(&mut pixels), None, &images, &mut glyphs()), Err(Error::Operand { at: 5 }));
            assert!(pixels.iter().all(|&p| p == 0xff00_0000), "{id} {sx} {sy} {w} {h}");
        }
        // Without images every IMAGE names nothing; an empty part never checks.
        let mut list = List::<256>::new();
        list.image(7, (0, 0, 1, 1), (0, 0));
        assert_eq!(run(list.as_bytes(), &mut surface(&mut pixels), None), Err(Error::Operand { at: 0 }));
        let mut list = List::<256>::new();
        list.image(7, (0, 0, 0, 1), (0, 0));
        assert_eq!(check(list.as_bytes()), Err(Error::Operand { at: 0 }));
        assert_eq!(check(&list.as_bytes()[..10]), Err(Error::Truncated { at: 0 }));
    }

    #[test]
    fn clip_and_surface_bound_every_write_and_damage() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        list.clip(10, 10, 5, 5).rect(-100, -100, 1000, 1000, 0xffff_ffff).line(0, 0, 39, 29, 0xff00_ff00);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(drawn.damage, Some(Rect { x: 10, y: 10, w: 5, h: 5 }));
        let lit = pixels.iter().filter(|&&p| p != 0xff00_0000).count();
        assert_eq!(lit, 25);
        // A clip partly outside is cut to the surface; an empty one resets.
        let mut list = List::<256>::new();
        list.clip(35, 25, 100, 100).rect(0, 0, 40, 30, 0xff11_1111).clip(0, 0, 0, 0).rect(0, 0, 1, 1, 0xff22_2222);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(at(&pixels, 39, 29), 0xff11_1111);
        assert_eq!(at(&pixels, 0, 0), 0xff22_2222);
        assert_eq!(drawn.damage, Some(Rect { x: 0, y: 0, w: 40, h: 30 }));
    }

    #[test]
    fn text_uses_wolfos_glyphs_and_scales() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        list.text(1, 1, 0xffff_ffff, 1, "I\nk").text(20, 1, 0x80ff_ffff, 1, "I");
        run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        for (left, ch, white) in [(1, 'I', 0xffff_ffff), (7, 'k', 0xffff_ffff), (20, 'I', 0xff80_8080)] {
            for (gy, bits) in terminal_render::unicode_glyph(ch).iter().enumerate() {
                for gx in 0..6 {
                    let lit = gx < 5 && bits & (0x10 >> gx) != 0;
                    let px = at(&pixels, left + gx, 1 + gy as u32);
                    assert_eq!(px, if lit { white } else { 0xff00_0000 }, "{ch} {gx},{gy}");
                }
            }
        }
        // Twice as large it is the same shape with smooth edges, whether the
        // list asks for it or the surface has twice the pixels.
        let mut large = List::<256>::new();
        large.text(2, 2, 0xffff_ffff, 2, "kş");
        let mut twice = vec![0xff00_0000; (W * H) as usize];
        run(large.as_bytes(), &mut surface(&mut twice), None).unwrap();
        for x in 0..5 {
            for y in 0..9 {
                let lit = terminal_render::unicode_glyph('k')[y as usize] & (0x10 >> x) != 0;
                let ink: u32 = (0..4).map(|n| at(&twice, 2 + 2 * x + n % 2, 2 + 2 * y + n / 2) & 0xff).sum();
                assert!(if lit { ink > 500 } else { ink < 520 }, "{x},{y} {ink}");
            }
        }
        let mut small = List::<256>::new();
        small.text(1, 1, 0xffff_ffff, 1, "kş");
        let mut fine = vec![0xff00_0000; (W * H) as usize];
        run(small.as_bytes(), &mut Surface { pixels: &mut fine, width: W / 2, height: H / 2, percent: 200 }, None).unwrap();
        assert!(fine == twice);
        // Turkish letters draw too.
        let mut list = List::<256>::new();
        list.clear(0).text(0, 0, 0xffff_ffff, 1, "ğş");
        assert_eq!(check(list.as_bytes()), Ok(2));
    }

    #[test]
    fn bitmaps_blend_each_pixel() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        list.bitmap(38, 28, 3, 2, &[0xffff_0000, 0x00ff_ffff, 0xff00_ff00, 0xff00_00ff, 0xffff_ffff, 0xff12_3456]);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(at(&pixels, 38, 28), 0xffff_0000);
        assert_eq!(at(&pixels, 39, 28), 0xff00_0000);
        assert_eq!(at(&pixels, 38, 29), 0xff00_00ff);
        assert_eq!(at(&pixels, 39, 29), 0xffff_ffff);
        assert_eq!(drawn.damage, Some(Rect { x: 38, y: 28, w: 2, h: 2 }));
    }

    /// A surface of `W` x `H` units at `percent`, with a red ground.
    fn detailed_run(list: &[u8], percent: u16) -> (Vec<u32>, u32, Drawn) {
        let (w, h) = (detailed(W, percent), detailed(H, percent));
        let mut pixels = vec![0xff40_0000; (w * h) as usize];
        let drawn = run_with(
            list, &mut Surface { pixels: &mut pixels, width: W, height: H, percent }, None, &gallery(), &mut glyphs(),
        ).unwrap();
        assert!(pixels.iter().all(|p| p >> 24 == 0xff));
        (pixels, w, drawn)
    }

    #[test]
    fn at_a_whole_scale_every_unit_is_a_square_of_its_colour() {
        let mut list = List::<256>::new();
        list.rect(3, 4, 5, 2, 0xff_12_34_56).rect(6, 3, 9, 9, 0x40_ff_ff_00).bitmap(1, 20, 2, 2, &[1, 2, 3, 0xff00_0004])
            .image(7, (1, 0, 3, 3), (30, 25)).clip(20, 20, 6, 6).rect(-5, -5, 60, 60, 0xff77_7777);
        let (plain, _, drawn) = detailed_run(list.as_bytes(), 100);
        for n in [2, 3, 4] {
            let (pixels, w, fine) = detailed_run(list.as_bytes(), n * 100);
            for (at, &px) in pixels.iter().enumerate() {
                let (x, y) = (at as u32 % w / u32::from(n), at as u32 / w / u32::from(n));
                assert_eq!(px, plain[(y * W + x) as usize], "{n} {x},{y}");
            }
            assert_eq!(fine, drawn);
        }
    }

    #[test]
    fn shapes_meet_and_nothing_is_lost_at_any_scale() {
        for percent in [75, 100, 125, 150, 175, 200, 250, 300, 400] {
            // Two halves of the surface, half clear: no pixel is drawn twice
            // nor left out where they meet.
            let mut list = List::<256>::new();
            list.rect(0, 0, 13, H as u16, 0x80ff_ffff).rect(13, 0, W as u16 - 13, H as u16, 0x80ff_ffff);
            let (pixels, _, drawn) = detailed_run(list.as_bytes(), percent);
            assert!(pixels.iter().all(|&p| p == blend(0x80ff_ffff, 0xff40_0000)), "{percent}");
            assert_eq!(drawn.damage, Some(Rect { x: 0, y: 0, w: W, h: H }));
            // A line one unit wide shows wherever it is, whole, and its
            // half-clear pixels are drawn once.
            for at in 0..H as i16 {
                let mut list = List::<256>::new();
                list.line(0, at, W as i16 - 1, at, 0x80ff_ffff);
                let (pixels, w, _) = detailed_run(list.as_bytes(), percent);
                let lit = pixels.iter().filter(|&&p| p != 0xff40_0000).count() as u32;
                assert!(lit >= w && lit.is_multiple_of(w), "{percent} {at} {lit}");
                assert!(pixels.iter().all(|&p| p == 0xff40_0000 || p == blend(0x80ff_ffff, 0xff40_0000)));
            }
            // Sloped lines reach from their first unit through their last.
            for (x0, y0, x1, y1) in [(2, 3, 30, 11), (30, 11, 2, 3), (5, 25, 9, 2), (9, 2, 5, 25), (4, 4, 4, 4)] {
                let mut list = List::<256>::new();
                list.line(x0, y0, x1, y1, 0x80ff_ffff);
                let (pixels, w, drawn) = detailed_run(list.as_bytes(), percent);
                assert!(pixels.iter().all(|&p| p == 0xff40_0000 || p == blend(0x80ff_ffff, 0xff40_0000)));
                let unit = |v: i16| detailed(v as u32, percent);
                for (x, y) in [(x0, y0), (x1, y1)] {
                    let mut unit = (unit(y)..unit(y + 1).max(unit(y) + 1)).flat_map(|y| (unit(x)..unit(x + 1).max(unit(x) + 1)).map(move |x| (x, y)));
                    assert!(unit.any(|(x, y)| pixels[(y * w + x) as usize] != 0xff40_0000), "{percent} {x},{y}");
                }
                let d = drawn.damage.unwrap();
                let around = (x0.min(x1) as u32, y0.min(y1) as u32, x0.abs_diff(x1) as u32 + 1, y0.abs_diff(y1) as u32 + 1);
                assert!(d.x.abs_diff(around.0) <= 1 && d.y.abs_diff(around.1) <= 1, "{percent} {d:?} {around:?}");
                assert!(d.w.abs_diff(around.2) <= 2 && d.h.abs_diff(around.3) <= 2, "{percent} {d:?} {around:?}");
            }
        }
    }

    /// An image with a pixel for each of the surface's in a part of it.
    struct Fine(u32, u32, Vec<u32>);

    impl Images for Fine {
        fn image(&self, _: u32) -> Option<(u32, u32, &[u32])> {
            Some((self.0, self.1, &self.2))
        }
    }

    #[test]
    fn a_stretched_image_is_copied_where_it_has_the_surfaces_pixels() {
        for percent in [75, 100, 125, 150, 175, 200, 250, 300, 400] {
            let first = |unit: u32| detailed(unit, percent);
            let (w, h) = (first(7 + 20) - first(7), first(5 + 9) - first(5));
            let image = Fine(w, h, (0..w * h).map(|n| 0xff00_0000 | n * 7919).collect());
            let mut list = List::<256>::new();
            list.stretch(1, (0, 0, w as u16, h as u16), (7, 5), (20, 9));
            let size = (first(W), first(H));
            let mut pixels = vec![0xff00_0000; (size.0 * size.1) as usize];
            let mut surface = Surface { pixels: &mut pixels, width: W, height: H, percent };
            run_with(list.as_bytes(), &mut surface, None, &image, &mut glyphs()).unwrap();
            for y in 0..h {
                for x in 0..w {
                    let shown = pixels[((first(5) + y) * size.0 + first(7) + x) as usize];
                    assert_eq!(shown, image.2[(y * w + x) as usize], "{percent} {x},{y}");
                }
            }
        }
        // Made smaller, a pixel shows the mean of what it stands for; what
        // is clear counts for how clear it is, not for its colour.
        let image = Fine(4, 2, vec![0xffff_0000, 0xff00_00ff, 0xff00_ff00, 0x00ff_ffff, 0xffff_0000, 0xff00_00ff, 0xff00_ff00, 0x00ff_ffff]);
        let mut list = List::<256>::new();
        list.stretch(1, (0, 0, 4, 2), (0, 0), (2, 1));
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        run_with(list.as_bytes(), &mut surface(&mut pixels), None, &image, &mut glyphs()).unwrap();
        assert_eq!(pixels[..3], [0xff80_0080, blend(0x8000_ff00, 0xff00_0000), 0xff00_0000]);
        // A part outside the image, and no room to draw it in, don't check.
        for (part, over) in [((1, 0, 4, 2), (2, 1)), ((0, 0, 4, 2), (0, 1))] {
            let mut list = List::<256>::new();
            list.stretch(1, part, (0, 0), over);
            assert!(run_with(list.as_bytes(), &mut surface(&mut pixels), None, &image, &mut glyphs()).is_err());
        }
    }

    #[test]
    fn a_list_writes_no_more_pixels_than_its_budget() {
        // 256 times the whole of the largest window, four times its size.
        let mut list = vec![];
        for n in 0..MAX_COMMANDS as u32 {
            list.push(CLEAR);
            list.extend((0xff00_0000 | n).to_le_bytes());
        }
        let (w, h) = (1024, 768);
        for (percent, whole) in [(100, 256), (200, 64), (400, 16)] {
            let mut pixels = vec![0; (detailed(w, percent) * detailed(h, percent)) as usize];
            let drawn = run(&list, &mut Surface { pixels: &mut pixels, width: w, height: h, percent }, None).unwrap();
            assert_eq!(drawn.skipped, 256 - whole, "{percent}");
            assert!(pixels.iter().all(|&p| p == 0xff00_0000 | (whole as u32 - 1)));
        }
    }

    #[test]
    fn a_bad_list_draws_nothing() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut good = List::<256>::new();
        good.clear(0xffff_ffff);
        for bad_tail in [&[9u8][..], &[RECT, 1, 2], &[TEXT, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 0xff, 0xfe], &[TEXT, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0]] {
            let mut list = good.as_bytes().to_vec();
            list.extend_from_slice(bad_tail);
            assert!(run(&list, &mut surface(&mut pixels), None).is_err(), "{bad_tail:?}");
            assert!(pixels.iter().all(|&p| p == 0xff00_0000));
        }
        assert_eq!(check(&[CLEAR, 0, 0, 0, 0].repeat(MAX_COMMANDS + 1)), Err(Error::TooMany));
        assert_eq!(check(&vec![0u8; MAX_LIST + 1]), Err(Error::TooLong));
        assert_eq!(check(&[]), Ok(0));
    }

    impl Canvas<'_, '_> {
        /// `triangle` as it is defined: every weight and every quotient
        /// worked out for every pixel of the box around it.
        fn triangle_by_definition(&mut self, scene: &mut Scene<'_, '_>, v: [Vertex; 3]) {
            // Twice the area, signed; doubled coordinates put pixel centres
            // on whole numbers.
            let edge = |a: Vertex, b: Vertex, px: i64, py: i64| {
                (2 * (b.x - a.x) as i64) * (py - 2 * a.y as i64) - (2 * (b.y - a.y) as i64) * (px - 2 * a.x as i64)
            };
            let area = edge(v[0], v[1], 2 * v[2].x as i64, 2 * v[2].y as i64);
            if area == 0 {
                return;
            }
            let (cx0, cy0, cx1, cy1) = self.pixels;
            let x0 = v.iter().map(|p| p.x).min().unwrap_or(0).max(cx0);
            let y0 = v.iter().map(|p| p.y).min().unwrap_or(0).max(cy0);
            let x1 = (v.iter().map(|p| p.x).max().unwrap_or(0) + 1).min(cx1);
            let y1 = (v.iter().map(|p| p.y).max().unwrap_or(0) + 1).min(cy1);
            if x0 >= x1 || y0 >= y1 {
                return;
            }
            let cost = (x1 - x0) as u64 * (y1 - y0) as u64 * (scene.shader.len() as u64 / 4 + 1);
            if cost > scene.budget {
                scene.skipped += 1;
                return;
            }
            scene.budget -= cost;
            let (texels, sizes) = (&scene.textures, &scene.sizes);
            let textures: [wolfir::Texture<'_>; wolfir::TEXTURES] = core::array::from_fn(|slot| {
                let (width, height) = sizes[slot];
                wolfir::Texture { width, height, texels: &texels[slot][..width * height] }
            });
            let width = self.row;
            let mut touched = false;
            for y in y0..y1 {
                for x in x0..x1 {
                    let (px, py) = (2 * x as i64 + 1, 2 * y as i64 + 1);
                    let mut w = [edge(v[1], v[2], px, py), edge(v[2], v[0], px, py), edge(v[0], v[1], px, py)];
                    if area < 0 {
                        w = w.map(|e| -e);
                    }
                    if w.iter().any(|&e| e < 0) {
                        continue;
                    }
                    // Each vertex weighs its edge function times its q: with
                    // q = 1 the weights sum to the area, as before RASTER.
                    let p = [0, 1, 2].map(|i| i128::from(w[i]) * i128::from(v[i].q));
                    let total = p[0] + p[1] + p[2];
                    let mix = |a: [i64; 3]| {
                        ((i128::from(a[0]) * p[0] + i128::from(a[1]) * p[1] + i128::from(a[2]) * p[2]) / total) as i32
                    };
                    let z = mix([v[0].z as i64, v[1].z as i64, v[2].z as i64]).clamp(0, 0xfffe);
                    let at = y as usize * width + x as usize;
                    let blending = scene.raster & RASTER_BLEND != 0;
                    if scene.testing {
                        if let Some(depth) = scene.depth.as_deref_mut() {
                            if z as u16 >= depth[at] {
                                continue;
                            }
                            // A blended pixel shows what is behind it, so it
                            // must not hide what is drawn there later.
                            if !blending {
                                depth[at] = z as u16;
                            }
                        }
                    }
                    let channel = |shift: u32| mix(v.map(|p| ((p.color >> shift) & 0xff) as i64));
                    let (r, g, b) = (channel(16), channel(8), channel(0));
                    let color = if scene.shader.is_empty() {
                        (r as u32) << 16 | (g as u32) << 8 | b as u32
                    } else {
                        let (u, vv) = (mix(v.map(|p| p.u as i64)), mix(v.map(|p| p.v as i64)));
                        let mut inputs = [0; wolfir::INPUTS];
                        for (input, value) in [
                            (wolfir::IN_R, r), (wolfir::IN_G, g), (wolfir::IN_B, b), (wolfir::IN_A, 255),
                            (wolfir::IN_U, u), (wolfir::IN_V, vv), (wolfir::IN_X, x), (wolfir::IN_Y, y), (wolfir::IN_Z, z),
                        ] {
                            inputs[usize::from(input)] = value;
                        }
                        let fragment = wolfir::Fragment { inputs };
                        wolfir::run(scene.shader, &fragment, &textures)
                    };
                    self.surface.pixels[at] = if blending {
                        let alpha = channel(24).clamp(0, 255) as u32;
                        blend(alpha << 24 | color, self.surface.pixels[at])
                    } else {
                        0xff00_0000 | color
                    };
                    touched = true;
                }
            }
            if touched {
                self.touch(x0, y0, x1, y1);
            }
        }
    }

    fn scene<'l, 'd>(shader: &'l [u8], depth: Option<&'d mut [u16]>, raster: u8) -> Scene<'l, 'd> {
        let mut scene = Scene {
            testing: depth.is_some(), depth, textures: [[0; MAX_TEXTURE * MAX_TEXTURE]; wolfir::TEXTURES], sizes: [(0, 0); wolfir::TEXTURES],
            shader, matrix: [0; 12], view: (0, 0, 1), budget: 1 << 40, skipped: 0, raster, percent: 100,
        };
        scene.sizes[0] = (4, 4);
        for (n, texel) in scene.textures[0].iter_mut().enumerate() {
            *texel = (n as u32).wrapping_mul(0x9e37_79b9) & 0xff_ffff;
        }
        scene
    }

    fn filled(v: [Vertex; 3], shader: &[u8], raster: u8, by_definition: bool, clip: (i32, i32, i32, i32)) -> (Vec<u32>, Vec<u16>, Option<Rect>) {
        let mut pixels = vec![0xff40_5060u32; (W * H) as usize];
        let mut depth = vec![0x9000u16; (W * H) as usize];
        let mut surface = Surface { pixels: &mut pixels, width: W, height: H, percent: 100 };
        let mut canvas = Canvas { surface: &mut surface, row: W as usize, clip, pixels: clip, damage: None, left: 1 << 40, skipped: 0 };
        let mut scene = scene(shader, Some(&mut depth), raster);
        if by_definition { canvas.triangle_by_definition(&mut scene, v) } else { canvas.triangle(&mut scene, v) }
        let damage = canvas.damage;
        (pixels, depth, damage)
    }

    #[test]
    fn walking_a_triangle_gives_what_its_definition_does() {
        let mut seed = 7u64;
        let mut some = |n: i64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) as i64) % n
        };
        // r and g by u and v, b by z's low part, times the texture.
        let shader = [
            [wolfir::OP_IN, 0, wolfir::IN_U, 0], [wolfir::OP_IN, 1, wolfir::IN_V, 0], [wolfir::OP_TEX, 2, 0, 0],
            [wolfir::OP_CHAN, 3, 2, 1], [wolfir::OP_IN, 4, wolfir::IN_R, 0], [wolfir::OP_ADD, 3, 3, 4], [wolfir::OP_OUT, 0, 1, 3],
        ].concat();
        assert!(wolfir::check(&shader).is_ok());
        let (mut drawn, mut perspective) = (0, 0);
        for round in 0..6000 {
            // Small ones, ones over the edges, and slivers far out of sight.
            let reach = [50, 200, 60_000][round % 3];
            let q = round % 4;
            let mut corner = || Vertex {
                x: (some(reach) - reach / 4) as i32, y: (some(reach) - reach / 4) as i32, z: some(0xffff) as i32,
                color: some(1 << 32) as u32, u: some(256) as i32, v: some(256) as i32,
                // As `place` has it, for z from 1 to 4095; or the same for all.
                q: match q { 0 => 1, 1 => 77, _ => PERSPECTIVE_ONE / (NEAR + some(4094 << 16)) },
            };
            let mut v = [corner(), corner(), corner()];
            if round % 11 == 0 {
                v[1].y = v[0].y;
            }
            if round % 7 == 0 {
                // Quotients that are whole numbers everywhere.
                for n in 1..3 {
                    v[n] = Vertex { x: v[n].x, y: v[n].y, q: v[n].q, ..v[0] };
                }
            }
            let clip = if round % 5 == 0 { (7, 3, 31, 22) } else { (0, 0, W as i32, H as i32) };
            for (program, raster) in [(&[][..], 0), (&shader[..], 0), (&shader[..], RASTER_BLEND)] {
                let (now, defined) = (filled(v, program, raster, false, clip), filled(v, program, raster, true, clip));
                assert!(now == defined, "round {round}: {v:?}");
                drawn += usize::from(now.2.is_some());
                perspective += usize::from(now.2.is_some() && q > 1);
            }
        }
        assert!(drawn > 5000 && perspective > 2000, "{drawn} {perspective}");
    }

    #[test]
    #[ignore = "a measurement, run by hand"]
    fn how_long_triangles_take() {
        const S: u32 = 512;
        let corner = |x, y, z, color, q| Vertex { x, y, z, color, u: x / 2, v: y / 2, q };
        for (what, q) in [("even", [1, 1, 1]), ("perspective", [1 << 32, 1 << 30, 1 << 29])] {
            let v = [corner(3, 5, 100, 0xffff_0000, q[0]), corner(500, 90, 9000, 0xff00_ff00, q[1]), corner(120, 505, 20_000, 0xff00_00ff, q[2])];
            for by_definition in [true, false] {
                let mut pixels = vec![0u32; (S * S) as usize];
                let mut surface = Surface { pixels: &mut pixels, width: S, height: S, percent: 100 };
                let all = (0, 0, S as i32, S as i32);
                let mut canvas = Canvas { surface: &mut surface, row: S as usize, clip: all, pixels: all, damage: None, left: 1 << 40, skipped: 0 };
                let mut scene = scene(&[], None, 0);
                let from = std::time::Instant::now();
                for _ in 0..50 {
                    if by_definition { canvas.triangle_by_definition(&mut scene, v) } else { canvas.triangle(&mut scene, v) }
                }
                println!("{what} by_definition={by_definition}: {} us a triangle", from.elapsed().as_micros() / 50);
            }
        }
    }

    const RED: u32 = 0xffff_0000;
    const GREEN: u32 = 0xff00_ff00;
    const BLUE: u32 = 0xff00_00ff;

    #[test]
    fn triangles_fill_inside_their_edges_with_colours_mixed() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        // A right triangle, its right angle at (0, 0); the other winding
        // fills the same pixels.
        list.triangle(false, [(0, 0, 0, RED, 0, 0), (20, 0, 0, RED, 0, 0), (0, 20, 0, RED, 0, 0)]);
        list.triangle(false, [(30, 0, 0, GREEN, 0, 0), (30, 10, 0, GREEN, 0, 0), (39, 0, 0, GREEN, 0, 0)]);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!((drawn.commands, drawn.skipped), (2, 0));
        assert_eq!(at(&pixels, 1, 1), RED);
        assert_eq!(at(&pixels, 15, 15), 0xff00_0000, "beyond the hypotenuse");
        assert_eq!(at(&pixels, 31, 1), GREEN);
        assert_eq!(drawn.damage, Some(Rect { x: 0, y: 0, w: 40, h: 21 }));
        // Colours mix: red to blue across, halfway is half of each.
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        list.triangle(false, [(0, 0, 0, RED, 0, 0), (0, 29, 0, RED, 0, 0), (39, 15, 0, BLUE, 0, 0)]);
        run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        let mid = at(&pixels, 19, 15);
        assert!((0x70..=0x90).contains(&(mid >> 16 & 0xff)) && (0x70..=0x90).contains(&(mid & 0xff)), "{mid:#x}");
        // The clip bounds it.
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        list.clip(5, 5, 5, 5).triangle(false, [(-100, -100, 0, RED, 0, 0), (100, -100, 0, RED, 0, 0), (0, 100, 0, RED, 0, 0)]);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(pixels.iter().filter(|&&p| p == RED).count(), 25);
        assert_eq!(drawn.damage, Some(Rect { x: 5, y: 5, w: 5, h: 5 }));
    }

    #[test]
    fn the_depth_buffer_keeps_the_nearer_pixel() {
        let quad = |list: &mut List<1024>, z: i16, color: u32, x1: i16| {
            list.triangle(false, [(0, 0, z, color, 0, 0), (x1, 0, z, color, 0, 0), (0, 30, z, color, 0, 0)]);
            list.triangle(false, [(x1, 0, z, color, 0, 0), (x1, 30, z, color, 0, 0), (0, 30, z, color, 0, 0)]);
        };
        let mut list = List::<1024>::new();
        list.depth(true);
        quad(&mut list, 500, GREEN, 20);
        quad(&mut list, 900, BLUE, 40);
        quad(&mut list, 100, RED, 10);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut depth = vec![0u16; (W * H) as usize];
        run(list.as_bytes(), &mut surface(&mut pixels), Some(&mut depth)).unwrap();
        assert_eq!(at(&pixels, 5, 10), RED, "nearest");
        assert_eq!(at(&pixels, 15, 10), GREEN, "nearer than blue, drawn first");
        assert_eq!(at(&pixels, 30, 10), BLUE);
        assert_eq!(depth[10 * W as usize + 15], 500);
        // Without a buffer, or with DEPTH off, the last drawn wins.
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(at(&pixels, 15, 10), BLUE);
        // A buffer smaller than the surface is not used.
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut small = vec![0u16; 10];
        run(list.as_bytes(), &mut surface(&mut pixels), Some(&mut small)).unwrap();
        assert_eq!(at(&pixels, 15, 10), BLUE);
    }

    #[test]
    fn shaders_sample_textures_with_mixed_coordinates() {
        // u runs 0 to 255 across, v down: the four texels in four corners,
        // their red and blue swapped by the program.
        let program = [
            [wolfir::OP_IN, 0, wolfir::IN_U, 0], [wolfir::OP_IN, 1, wolfir::IN_V, 0],
            [wolfir::OP_TEX, 2, 3, 0], [wolfir::OP_CHAN, 3, 2, 0], [wolfir::OP_CHAN, 4, 2, 1],
            [wolfir::OP_CHAN, 5, 2, 2], [wolfir::OP_OUT, 5, 4, 3],
        ]
        .concat();
        let mut list = List::<1024>::new();
        list.texture(3, 2, 2, &[RED, GREEN, BLUE, 0xffff_ffff]).shader(&program);
        list.triangle(false, [(0, 0, 0, 0, 0, 0), (40, 0, 0, 0, 255, 0), (0, 30, 0, 0, 0, 255)]);
        list.triangle(false, [(40, 0, 0, 0, 255, 0), (40, 30, 0, 0, 255, 255), (0, 30, 0, 0, 0, 255)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(at(&pixels, 2, 2), BLUE, "red, swapped");
        assert_eq!(at(&pixels, 37, 2), GREEN);
        assert_eq!(at(&pixels, 2, 27), RED, "blue, swapped");
        assert_eq!(at(&pixels, 37, 27), 0xffff_ffff);
        // SHADER with no instructions goes back to the mixed colour.
        let mut list = List::<1024>::new();
        list.shader(&program).shader(&[]);
        list.triangle(false, [(0, 0, 0, RED, 0, 0), (40, 0, 0, RED, 0, 0), (0, 30, 0, RED, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(at(&pixels, 2, 2), RED);
    }

    #[test]
    fn three_d_triangles_are_transformed_and_projected() {
        const ONE: i32 = 1 << 16;
        // Identity, moved 10 units away; the view centred at (20, 15).
        let mut list = List::<1024>::new();
        list.matrix([ONE, 0, 0, 0, 0, ONE, 0, 0, 0, 0, ONE, 10 * ONE]).view(20, 15, 10).depth(true);
        list.triangle(true, [(0, 0, 0, RED, 0, 0), (10, 0, 0, RED, 0, 0), (0, 10, 0, RED, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut depth = vec![0u16; (W * H) as usize];
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), Some(&mut depth)).unwrap();
        // (0,0) -> (20,15), (10,0) -> (30,15), (0,10) -> (20,5): y is up.
        assert_eq!(at(&pixels, 22, 13), RED);
        assert_eq!(at(&pixels, 22, 17), 0xff00_0000);
        assert_eq!(depth[13 * W as usize + 22], 10 * 16);
        assert_eq!(drawn.skipped, 0);
        // Rotated a quarter turn about z: (10,0) goes to (0,10).
        let mut list = List::<1024>::new();
        list.matrix([0, -ONE, 0, 0, ONE, 0, 0, 0, 0, 0, ONE, 10 * ONE]).view(20, 15, 10);
        list.triangle(true, [(0, 0, 0, RED, 0, 0), (10, 0, 0, RED, 0, 0), (0, -10, 0, RED, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(at(&pixels, 22, 13), RED);
        // A vertex behind the eye: skipped, nothing drawn.
        let mut list = List::<1024>::new();
        list.matrix([ONE, 0, 0, 0, 0, ONE, 0, 0, 0, 0, ONE, 0]).view(20, 15, 10);
        list.triangle(true, [(0, 0, 5, RED, 0, 0), (10, 0, 5, RED, 0, 0), (0, 10, -5, RED, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!((drawn.skipped, drawn.damage), (1, None));
    }

    #[test]
    fn bad_3d_commands_are_refused_and_work_is_bounded() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        for bad in [
            &[DEPTH, 2][..], &[TEXTURE, 4, 1, 1, 0, 0, 0, 0], &[TEXTURE, 0, 0, 1], &[TEXTURE, 0, 17, 1],
            &[SHADER, 1, 99, 0, 0, 0], &[SHADER, 1, wolfir::OP_IN, 0, 0, 0], &[TRIANGLE, 0], &[MATRIX, 0, 0],
        ] {
            assert!(matches!(check(bad), Err(Error::Operand { .. } | Error::Truncated { .. })), "{bad:?}");
            assert!(run(bad, &mut surface(&mut pixels), None).is_err());
        }
        assert!(pixels.iter().all(|&p| p == 0xff00_0000));
        // A long shader over a large area: the budget runs out and the
        // rest of the triangles are skipped, counted.
        let long = [[wolfir::OP_IN, 0, wolfir::IN_R, 0]; 63].concat();
        let mut program = long.clone();
        program.extend([wolfir::OP_OUT, 0, 0, 0]);
        let mut list = List::<4096>::new();
        list.shader(&program);
        for _ in 0..40 {
            list.triangle(false, [(-1000, -1000, 0, RED, 0, 0), (1000, -1000, 0, RED, 0, 0), (0, 1000, 0, RED, 0, 0)]);
        }
        let big = 400u32;
        let mut pixels = vec![0xff00_0000; (big * big) as usize];
        let drawn = run(list.as_bytes(), &mut Surface { pixels: &mut pixels, width: big, height: big, percent: 100 }, None).unwrap();
        assert_eq!(drawn.commands, 41);
        assert!(drawn.skipped > 0 && drawn.skipped < 40, "{}", drawn.skipped);
    }

    const ONE: i32 = 1 << 16;

    #[test]
    fn raster_flags_are_checked() {
        assert_eq!(check(&[RASTER, RASTER_CLIP | RASTER_PERSPECTIVE | RASTER_BLEND]), Ok(1));
        assert_eq!(check(&[RASTER, 8]), Err(Error::Operand { at: 0 }));
        assert_eq!(check(&[RASTER]), Err(Error::Truncated { at: 0 }));
    }

    #[test]
    fn clipping_draws_the_part_in_front_of_the_eye() {
        // The same triangle as the skipped one above: two corners at z = 5,
        // one behind the eye.
        let mut list = List::<1024>::new();
        list.raster(RASTER_CLIP).matrix([ONE, 0, 0, 0, 0, ONE, 0, 0, 0, 0, ONE, 0]).view(20, 15, 10);
        list.triangle(true, [(0, 0, 5, RED, 0, 0), (10, 0, 5, RED, 0, 0), (0, 10, -5, RED, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(drawn.skipped, 0);
        // (0,0,5) and (10,0,5) land on (20,15) and (40,15); the cut edge is
        // far above, so the strip just above y = 15 is covered.
        assert_eq!(at(&pixels, 22, 14), RED);
        assert_eq!(at(&pixels, 22, 16), 0xff00_0000, "below the visible edge");
        // Wholly behind the eye: skipped and counted.
        let mut list = List::<1024>::new();
        list.raster(RASTER_CLIP).matrix([ONE, 0, 0, 0, 0, ONE, 0, 0, 0, 0, ONE, 0]).view(20, 15, 10);
        list.triangle(true, [(0, 0, -5, RED, 0, 0), (10, 0, -5, RED, 0, 0), (0, 10, 0, RED, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!((drawn.skipped, drawn.damage), (1, None));
    }

    #[test]
    fn the_cut_point_mixes_attributes_in_view_space() {
        let a = ViewVertex { x: 0, y: 0, z: 0, color: 0x0000_0000, u: 0, v: 0 };
        let b = ViewVertex { x: 4 << 16, y: 0, z: 2 << 16, color: 0xff_ff_ff_ff, u: 200, v: 100 };
        let c = crossing(a, b);
        assert_eq!((c.x, c.z, c.u, c.v), (2 << 16, NEAR, 100, 50));
        assert_eq!(c.color, 0x7f7f_7f7f);
        // One corner behind: a quad; two behind: a smaller triangle.
        let front = ViewVertex { z: 4 << 16, ..a };
        assert_eq!(clip_near([front, front, a]).1, 4);
        assert_eq!(clip_near([front, a, a]).1, 3);
        assert_eq!(clip_near([a, a, a]).1, 0);
    }

    /// A floor receding from z = 2 to z = 8, u running 0 to 255 with z,
    /// drawn with u as its grey level; the grey at the middle column of row
    /// 15.
    fn floor(flags: u8) -> u32 {
        const S: u32 = 64;
        let program = [[wolfir::OP_IN, 0, wolfir::IN_U, 0], [wolfir::OP_OUT, 0, 0, 0]].concat();
        let mut list = List::<1024>::new();
        list.raster(flags).shader(&program).matrix([ONE, 0, 0, 0, 0, ONE, 0, 0, 0, 0, ONE, 0]).view(32, 8, 16);
        list.triangle(true, [(-50, -2, 2, 0, 0, 0), (50, -2, 2, 0, 0, 0), (0, -2, 8, 0, 255, 0)]);
        let mut pixels = vec![0xff00_0000; (S * S) as usize];
        run(list.as_bytes(), &mut Surface { pixels: &mut pixels, width: S, height: S, percent: 100 }, None).unwrap();
        pixels[(15 * S + 32) as usize] & 0xff
    }

    #[test]
    fn perspective_puts_texture_coordinates_where_the_view_has_them() {
        // Row 15's centre sees the floor at z = 32 / 7.5, so u is
        // 255 * (z - 2) / 6, about 96. Mixing on the screen instead gives
        // about 180.
        let correct = floor(RASTER_PERSPECTIVE);
        assert!((93..=99).contains(&correct), "{correct}");
        let affine = floor(0);
        assert!((175..=185).contains(&affine), "{affine}");
    }

    #[test]
    fn perspective_keeps_flat_attributes_exact() {
        // Equal colours stay exactly equal whatever the weights.
        let mut list = List::<1024>::new();
        list.raster(RASTER_PERSPECTIVE).matrix([ONE, 0, 0, 0, 0, ONE, 0, 0, 0, 0, ONE, 0]).view(20, 15, 10);
        list.triangle(true, [(-20, -20, 2, GREEN, 0, 0), (20, -20, 9, GREEN, 0, 0), (0, 20, 30, GREEN, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        let lit: Vec<u32> = pixels.iter().copied().filter(|&p| p != 0xff00_0000).collect();
        assert!(lit.len() > 50 && lit.iter().all(|&p| p == GREEN), "{}", lit.len());
    }

    #[test]
    fn blended_triangles_show_what_is_behind_and_keep_the_depth() {
        let half_blue = 0x8000_00ff;
        let mut list = List::<1024>::new();
        list.depth(true).rect(0, 0, 40, 30, RED).raster(RASTER_BLEND);
        list.triangle(false, [(0, 0, 100, half_blue, 0, 0), (40, 0, 100, half_blue, 0, 0), (0, 30, 100, half_blue, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut depth = vec![0u16; (W * H) as usize];
        run(list.as_bytes(), &mut surface(&mut pixels), Some(&mut depth)).unwrap();
        assert_eq!(at(&pixels, 2, 2), blend(half_blue, RED));
        assert_eq!(depth[2 * W as usize + 2], 0xffff, "a blended pixel writes no depth");
        // Without RASTER_BLEND the same triangle is opaque.
        let mut list = List::<1024>::new();
        list.rect(0, 0, 40, 30, RED);
        list.triangle(false, [(0, 0, 100, half_blue, 0, 0), (40, 0, 100, half_blue, 0, 0), (0, 30, 100, half_blue, 0, 0)]);
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        run(list.as_bytes(), &mut surface(&mut pixels), None).unwrap();
        assert_eq!(at(&pixels, 2, 2), BLUE);
    }

    #[test]
    fn the_words_of_a_list_are_read_in_order_and_a_damaged_one_ends_them() {
        let mut list = List::<256>::new();
        list.rect(0, 0, 4, 4, RED).text(1, 2, RED, 1, "Sekiz").text(1, 12, RED, 2, "8 + ş");
        let read = |list: &[u8]| {
            let mut words = Vec::new();
            super::words(list, &mut |text| words.push(text.to_string()));
            words
        };
        let bytes = list.as_bytes();
        assert_eq!(read(bytes), ["Sekiz", "8 + ş"]);
        assert_eq!(read(&bytes[..bytes.len() - 1]), ["Sekiz"]);
        assert!(read(&[0xff; 9]).is_empty() && read(b"").is_empty());
    }
}
