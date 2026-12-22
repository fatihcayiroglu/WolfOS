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
//!
//! Every pixel a command writes is inside the clip and the surface; text
//! uses WolfOS's own glyphs (`terminal_render`). Nothing here touches a
//! GPU: a hardware WolfGPU backend must give the same pixels.

#[cfg(test)]
#[path = "terminal_render.rs"]
mod terminal_render;
#[cfg(not(test))]
use crate::terminal_render;

pub const CLEAR: u8 = 1;
pub const RECT: u8 = 2;
pub const LINE: u8 = 3;
pub const TEXT: u8 = 4;
pub const BITMAP: u8 = 5;
pub const CLIP: u8 = 6;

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
    TooLong,
    TooMany,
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

/// A window's pixels: `width` x `height`, row by row.
pub struct Surface<'a> {
    pub pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
}

/// What a list did: how many commands ran and the area they changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub commands: usize,
    pub damage: Option<Rect>,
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
        _ => Err(Error::Opcode { at }),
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
    /// x0, y0, x1, y1, exclusive at the end; always inside the surface.
    clip: (i32, i32, i32, i32),
    damage: Option<Rect>,
}

impl Canvas<'_, '_> {
    fn whole(&self) -> (i32, i32, i32, i32) {
        (0, 0, self.surface.width as i32, self.surface.height as i32)
    }

    /// Fill the part of the rectangle inside the clip.
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        let (cx0, cy0, cx1, cy1) = self.clip;
        let (x0, y0) = (x.max(cx0), y.max(cy0));
        let (x1, y1) = ((x + w).min(cx1), (y + h).min(cy1));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let width = self.surface.width as usize;
        for row in y0..y1 {
            let line = row as usize * width;
            for px in &mut self.surface.pixels[line + x0 as usize..line + x1 as usize] {
                *px = blend(color, *px);
            }
        }
        self.touch(x0, y0, x1, y1);
    }

    fn touch(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        let rect = Rect { x: x0 as u32, y: y0 as u32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 };
        self.damage = Some(self.damage.map_or(rect, |d| d.union(rect)));
    }

    fn plot(&mut self, x: i32, y: i32, color: u32) {
        self.fill(x, y, 1, 1, color);
    }

    fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let (mut x, mut y, mut err) = (x0, y0, dx + dy);
        loop {
            self.plot(x, y, color);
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

    fn text(&mut self, x: i32, y: i32, color: u32, scale: i32, text: &str) {
        let cell_w = terminal_render::CELL_W as i32;
        let mut pen = x;
        for ch in text.chars() {
            if ch == '\n' {
                continue;
            }
            let rows = terminal_render::unicode_glyph(ch);
            for (gy, bits) in rows.iter().enumerate() {
                for gx in 0..terminal_render::GLYPH_COLS as i32 {
                    if bits & (0x10 >> gx) != 0 {
                        self.fill(pen + gx * scale, y + gy as i32 * scale, scale, scale, color);
                    }
                }
            }
            pen += cell_w * scale;
            if pen > self.clip.2 {
                break;
            }
        }
    }
}

/// Run a checked list on `surface`. Nothing changes if the list fails the
/// check.
pub fn run(list: &[u8], surface: &mut Surface<'_>) -> Result<Drawn, Error> {
    let commands = check(list)?;
    if surface.pixels.len() < (surface.width * surface.height) as usize {
        return Err(Error::TooLong);
    }
    let mut canvas = Canvas { clip: (0, 0, surface.width as i32, surface.height as i32), surface, damage: None };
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
                canvas.text(i16_at(b, 1), i16_at(b, 3), u32_at(b, 5), i32::from(b[9]), text);
            }
            BITMAP => {
                let (x, y, w) = (i16_at(b, 1), i16_at(b, 3), usize::from(b[5]));
                for (i, px) in b[7..].chunks_exact(4).enumerate() {
                    let color = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                    canvas.plot(x + (i % w) as i32, y + (i / w) as i32, color);
                }
            }
            _ => {
                // CLIP: within the surface; an empty one means all of it.
                let (x, y, w, h) = (i16_at(b, 1), i16_at(b, 3), u16_at(b, 5) as i32, u16_at(b, 7) as i32);
                let whole = canvas.whole();
                canvas.clip = if w == 0 || h == 0 {
                    whole
                } else {
                    let (x0, y0) = (x.clamp(0, whole.2), y.clamp(0, whole.3));
                    (x0, y0, (x + w).clamp(x0, whole.2), (y + h).clamp(y0, whole.3))
                };
            }
        }
        at += n;
    }
    Ok(Drawn { commands, damage: canvas.damage })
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

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 40;
    const H: u32 = 30;

    fn surface(pixels: &mut Vec<u32>) -> Surface<'_> {
        Surface { pixels, width: W, height: H }
    }

    fn at(pixels: &[u32], x: u32, y: u32) -> u32 {
        pixels[(y * W + x) as usize]
    }

    #[test]
    fn clear_rect_and_blend() {
        let mut pixels = vec![0u32; (W * H) as usize];
        let mut list = List::<256>::new();
        list.clear(0x00_10_20_30).rect(5, 5, 10, 4, 0xff_ff_00_00).rect(10, 6, 10, 10, 0x80_00_00_ff);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels)).unwrap();
        assert_eq!(drawn.commands, 3);
        assert_eq!(drawn.damage, Some(Rect { x: 0, y: 0, w: W, h: H }));
        // CLEAR is always opaque; RECT replaces; half alpha blends.
        assert_eq!(at(&pixels, 0, 0), 0xff10_2030);
        assert_eq!(at(&pixels, 6, 6), 0xffff_0000);
        assert_eq!(at(&pixels, 12, 7), blend(0x8000_00ff, 0xffff_0000));
        assert_eq!(blend(0x8000_00ff, 0xffff_0000), 0xff7f_0080);
        assert!(pixels.iter().all(|p| p >> 24 == 0xff));
    }

    #[test]
    fn clip_and_surface_bound_every_write_and_damage() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        list.clip(10, 10, 5, 5).rect(-100, -100, 1000, 1000, 0xffff_ffff).line(0, 0, 39, 29, 0xff00_ff00);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels)).unwrap();
        assert_eq!(drawn.damage, Some(Rect { x: 10, y: 10, w: 5, h: 5 }));
        let lit = pixels.iter().filter(|&&p| p != 0xff00_0000).count();
        assert_eq!(lit, 25);
        // A clip partly outside is cut to the surface; an empty one resets.
        let mut list = List::<256>::new();
        list.clip(35, 25, 100, 100).rect(0, 0, 40, 30, 0xff11_1111).clip(0, 0, 0, 0).rect(0, 0, 1, 1, 0xff22_2222);
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels)).unwrap();
        assert_eq!(at(&pixels, 39, 29), 0xff11_1111);
        assert_eq!(at(&pixels, 0, 0), 0xff22_2222);
        assert_eq!(drawn.damage, Some(Rect { x: 0, y: 0, w: 40, h: 30 }));
    }

    #[test]
    fn text_uses_wolfos_glyphs_and_scales() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut list = List::<256>::new();
        list.text(1, 1, 0xffff_ffff, 2, "I");
        run(list.as_bytes(), &mut surface(&mut pixels)).unwrap();
        let glyph = terminal_render::unicode_glyph('I');
        for (gy, bits) in glyph.iter().enumerate() {
            for gx in 0..5u32 {
                let lit = bits & (0x10 >> gx) != 0;
                let px = at(&pixels, 1 + gx * 2 + 1, 1 + gy as u32 * 2 + 1);
                assert_eq!(px == 0xffff_ffff, lit, "{gx},{gy}");
            }
        }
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
        let drawn = run(list.as_bytes(), &mut surface(&mut pixels)).unwrap();
        assert_eq!(at(&pixels, 38, 28), 0xffff_0000);
        assert_eq!(at(&pixels, 39, 28), 0xff00_0000);
        assert_eq!(at(&pixels, 38, 29), 0xff00_00ff);
        assert_eq!(at(&pixels, 39, 29), 0xffff_ffff);
        assert_eq!(drawn.damage, Some(Rect { x: 38, y: 28, w: 2, h: 2 }));
    }

    #[test]
    fn a_bad_list_draws_nothing() {
        let mut pixels = vec![0xff00_0000; (W * H) as usize];
        let mut good = List::<256>::new();
        good.clear(0xffff_ffff);
        for bad_tail in [&[9u8][..], &[RECT, 1, 2], &[TEXT, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 0xff, 0xfe], &[TEXT, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0]] {
            let mut list = good.as_bytes().to_vec();
            list.extend_from_slice(bad_tail);
            assert!(run(&list, &mut surface(&mut pixels)).is_err(), "{bad_tail:?}");
            assert!(pixels.iter().all(|&p| p == 0xff00_0000));
        }
        assert_eq!(check(&[CLEAR, 0, 0, 0, 0].repeat(MAX_COMMANDS + 1)), Err(Error::TooMany));
        assert_eq!(check(&vec![0u8; MAX_LIST + 1]), Err(Error::TooLong));
        assert_eq!(check(&[]), Ok(0));
    }
}
