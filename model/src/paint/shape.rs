//! Shapes with smooth edges (ADR-0620): rounded surfaces, their edges and
//! shadows, strokes for signs, and what lies behind all windows. Whole
//! numbers only; a colour's alpha says how much of what is under it shows.
//!
//! Every shape is worked out for each pixel by itself, so a tile painted
//! alone is the same as that part of the whole screen.

use super::{Covers, Painter, Span, mix};
use crate::typeset::Letters;

/// 256ths of a pixel.
const ONE: i64 = 256;
/// A stroke's units: this many to one of the window's.
pub const POINT: i32 = 16;

fn root(v: i64) -> i64 {
    (v.max(0) as u64).isqrt() as i64
}

/// The place between two colours, `part` 255ths of the way to `to`.
pub fn between(from: u32, to: u32, part: u32) -> u32 {
    mix(to, from, part.min(255))
}

/// `colour` with `alpha` 255ths of itself.
pub const fn clear(colour: u32, alpha: u8) -> u32 {
    colour & 0xff_ffff | (alpha as u32) << 24
}

/// How far a point is inside (below zero) or outside of a rounded box, all
/// in 256ths of a pixel.
fn off(x: i64, y: i64, area: (i64, i64, i64, i64), radius: i64) -> i64 {
    let beyond = |v: i64, from: i64, to: i64| (from + radius - v).max(v - (to - radius));
    let (dx, dy) = (beyond(x, area.0, area.2), beyond(y, area.1, area.3));
    let outside = if dx > 0 && dy > 0 { root(dx * dx + dy * dy) } else { dx.max(dy) };
    outside - radius
}

/// How much of a pixel something covers whose edge is `off` from its middle.
fn cover(off: i64) -> u32 {
    ((ONE / 2 - off).clamp(0, ONE) * 255 / ONE) as u32
}

impl Painter<'_, '_> {
    /// Whether windows and bars can be drawn with letters of any width: the
    /// fonts are there.
    pub fn has_fonts(&self) -> bool {
        self.glyphs.type_setter.as_ref().is_some_and(|setter| setter.has('a'))
    }

    /// Draw a text of letters as wide as they are ([`Typesetter::label`]):
    /// how wide it got. None where that cannot be, without the fonts or for a
    /// text that needs a line to be set.
    ///
    /// [`Typesetter::label`]: crate::typeset::Typesetter::label
    pub fn label(&mut self, at: (i32, i32), high: u32, room: u32, text: &str, letters: Letters) -> Option<u32> {
        let setter = self.take_typesetter()?;
        let drawn = setter.label(self, at, high, room, text, letters);
        self.put_typesetter(setter);
        drawn
    }

    /// How wide that will be, in units.
    pub fn label_width(&self, text: &str, em: u32) -> Option<u32> {
        Some(self.glyphs.type_setter.as_ref()?.width(text, em)?.div_ceil(10))
    }

    /// How much of the tile a window with round corners covers: what is
    /// under a corner shows.
    pub fn covers_round(&self, x: i32, y: i32, width: u32, height: u32, radius: u32) -> Covers {
        let all = self.covers(x, y, width, height);
        if all != Covers::All || radius == 0 {
            return all;
        }
        let by = radius as i32;
        let whole = |x, y, width: u32, height: u32| self.covers(x, y, width, height) == Covers::All;
        if whole(x + by, y, width.saturating_sub(2 * radius), height) || whole(x, y + by, width, height.saturating_sub(2 * radius)) {
            Covers::All
        } else {
            Covers::Some
        }
    }

    /// Put a colour, and how much of it, on each pixel of `part` that may be
    /// drawn: `at` is given its middle in 256ths of a pixel.
    fn each(&mut self, part: Span, mut at: impl FnMut(i64, i64) -> (u32, u32)) {
        let part = part.within(self.clip);
        if part.empty() {
            return;
        }
        let strength = u32::from(self.strength);
        for row in part.y0..part.y1 {
            let y = i64::from(row) * ONE + ONE / 2;
            for (x, pixel) in (part.x0..).zip(self.row_mut(row, part.x0, part.x1)) {
                let (colour, cover) = at(i64::from(x) * ONE + ONE / 2, y);
                let cover = cover * (colour >> 24) / 255 * strength / 255;
                match cover {
                    0 => {}
                    255 => *pixel = colour,
                    _ => *pixel = mix(colour, *pixel, cover),
                }
            }
        }
    }

    fn fine_area(part: Span) -> (i64, i64, i64, i64) {
        (i64::from(part.x0) * ONE, i64::from(part.y0) * ONE, i64::from(part.x1) * ONE, i64::from(part.y1) * ONE)
    }

    /// `units` of the window in 256ths of a pixel.
    fn long(&self, units: i64) -> i64 {
        units * i64::from(self.map.view.percent()) * i64::from(self.zoom) * ONE / (100 * i64::from(super::FULL))
    }

    /// No corner is rounder than half its shape.
    fn corner(&self, radius: u32, (x0, y0, x1, y1): (i64, i64, i64, i64)) -> i64 {
        self.long(radius.into()).min((x1 - x0) / 2).min((y1 - y0) / 2)
    }

    /// Fill a part of the window with round corners.
    pub fn round(&mut self, x: i32, y: i32, width: u32, height: u32, radius: u32, colour: u32) {
        self.fade(x, y, width, height, radius, (colour, colour));
    }

    /// The same from one colour at the top to another at the bottom.
    pub fn fade(&mut self, x: i32, y: i32, width: u32, height: u32, radius: u32, (top, bottom): (u32, u32)) {
        let part = self.part(x, y, width, height);
        let area = Self::fine_area(part);
        let radius = self.corner(radius, area);
        let tall = (area.3 - area.1).max(1);
        let alpha = |colour: u32| i64::from(colour >> 24);
        // The rows between the corners need no roots.
        self.each(part, |px, py| {
            let colour = if top == bottom {
                top
            } else {
                let down = ((py - area.1) * 255 / tall) as u32;
                let seen = alpha(top) + (alpha(bottom) - alpha(top)) * i64::from(down) / 255;
                clear(between(top, bottom, down), seen as u8)
            };
            let straight = py - area.1 >= radius && area.3 - py >= radius || px - area.0 >= radius && area.2 - px >= radius;
            (colour, if straight { 255 } else { cover(off(px, py, area, radius)) })
        });
    }

    /// Fill from one colour at the left to another at the right.
    pub fn sweep(&mut self, x: i32, y: i32, width: u32, height: u32, (left, right): (u32, u32)) {
        let mut part = self.part(x, y, width, height);
        part.y1 = part.y1.max(part.y0 + 1);
        let area = Self::fine_area(part);
        let wide = (area.2 - area.0).max(1);
        self.each(part, |px, _| {
            let along = (px - area.0) * 255 / wide;
            let alpha = i64::from(left >> 24) + (i64::from(right >> 24) - i64::from(left >> 24)) * along / 255;
            (clear(between(left, right, along as u32), alpha as u8), 255)
        });
    }

    /// Draw the edge of a part with round corners, inside it: a unit wide,
    /// and at least a pixel.
    pub fn round_edge(&mut self, x: i32, y: i32, width: u32, height: u32, radius: u32, colour: u32) {
        self.ring(x, y, width, height, radius, (1, colour));
    }

    /// The same, `thick` units wide.
    pub fn ring(&mut self, x: i32, y: i32, width: u32, height: u32, radius: u32, (thick, colour): (u32, u32)) {
        let part = self.part(x, y, width, height);
        let area = Self::fine_area(part);
        let radius = self.corner(radius, area);
        let thick = (self.long(thick.into()) / ONE).max(1) * ONE;
        // Only the four sides, not all that is between them.
        let deep = ((radius.max(thick) + ONE - 1) / ONE) as i32;
        let (top, bottom) = ((part.y0 + deep).min(part.y1), (part.y1 - deep).max(part.y0 + deep).min(part.y1));
        let wide = (thick / ONE) as i32;
        for side in [
            Span { y1: top, ..part }, Span { y0: bottom, ..part },
            Span { y0: top, y1: bottom, x1: (part.x0 + wide).min(part.x1), ..part },
            Span { y0: top, y1: bottom, x0: (part.x1 - wide).max(part.x0 + wide).min(part.x1), ..part },
        ] {
            self.each(side, |px, py| {
                let off = off(px, py, area, radius);
                (colour, cover(off) - cover(off + thick).min(cover(off)))
            });
        }
    }

    /// The soft shadow of a part of the window, `reach` units around it and
    /// `down` lower. It leaves the window: [`Painter::enter`] what holds it.
    pub fn shadow(&mut self, x: i32, y: i32, width: u32, height: u32, radius: u32, (reach, down, colour): (u32, i32, u32)) {
        let own = self.part(x, y, width, height);
        let whole = Self::fine_area(own);
        let round = self.corner(radius, whole);
        let area = Self::fine_area(self.part(x, y + down, width, height));
        let (reach, corner) = (self.long(reach.into()).max(1), self.corner(radius, area));
        let more = (reach / ONE + 1) as i32;
        let low = ((area.1 - whole.1) / ONE) as i32;
        let all = Span { x0: own.x0 - more, y0: own.y0 - more, x1: own.x1 + more, y1: own.y1 + more + low };
        let deep = ((round + ONE - 1) / ONE) as i32;
        // Where the window itself will be nothing of it is seen, but for its
        // corners.
        let (top, bottom) = (own.y0 + deep, (own.y1 - deep).max(own.y0 + deep));
        for side in [
            Span { y1: top, ..all }, Span { y0: bottom, ..all },
            Span { y0: top, y1: bottom, x1: own.x0, ..all }, Span { y0: top, y1: bottom, x0: own.x1, ..all },
        ] {
            self.each(side, |px, py| {
                if off(px, py, whole, round) < -ONE {
                    return (0, 0);
                }
                let near = (reach - off(px, py, area, corner).max(0)).max(0) * 255 / reach;
                (colour, (near * near / 255) as u32)
            });
        }
    }

    /// Draw a stroke with round ends, `thick` wide, between two points; all
    /// of it in [`POINT`]ths of the window's units.
    pub fn stroke(&mut self, from: (i32, i32), to: (i32, i32), thick: u32, colour: u32) {
        let corner = self.part(0, 0, 0, 0);
        let place = |(x, y): (i32, i32)| {
            let by = |v: i32| self.long(v.into()) / i64::from(POINT);
            (i64::from(corner.x0) * ONE + by(x), i64::from(corner.y0) * ONE + by(y))
        };
        let (a, b) = (place(from), place(to));
        // Never thinner than a pixel, or it would be too faint.
        let half = (self.long(thick.into()) / i64::from(POINT)).max(ONE) / 2;
        let pixel = |v: i64| v.div_euclid(ONE) as i32;
        let part = Span {
            x0: pixel(a.0.min(b.0) - half) - 1, y0: pixel(a.1.min(b.1) - half) - 1,
            x1: pixel(a.0.max(b.0) + half) + 2, y1: pixel(a.1.max(b.1) + half) + 2,
        };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = dx * dx + dy * dy;
        self.each(part, |px, py| {
            let (x, y) = (px - a.0, py - a.1);
            let along = (x * dx + y * dy).clamp(0, long);
            let near = if long == 0 { (0, 0) } else { (along * dx / long, along * dy / long) };
            let (x, y) = (x - near.0, y - near.1);
            (colour, cover(root(x * x + y * y) - half))
        });
    }

    /// A box with round corners at a place and of a size in [`POINT`]ths of a
    /// unit: filled, or a line around it, its middle on the edge.
    pub fn boxed(&mut self, ((x, y), (width, height)): ((i32, i32), (i32, i32)), radius: i32, line: Option<u32>, colour: u32) {
        let corner = self.part(0, 0, 0, 0);
        let long = |v: i32| self.long(v.into()) / i64::from(POINT);
        let (left, top) = (i64::from(corner.x0) * ONE + long(x), i64::from(corner.y0) * ONE + long(y));
        let area = (left, top, left + long(width), top + long(height));
        let radius = long(radius).min((area.2 - area.0) / 2).min((area.3 - area.1) / 2);
        let half = line.map(|thick| (self.long(thick.into()) / i64::from(POINT)).max(ONE) / 2);
        let more = half.unwrap_or(0);
        let pixel = |v: i64| v.div_euclid(ONE) as i32;
        let part = Span { x0: pixel(area.0 - more) - 1, y0: pixel(area.1 - more) - 1, x1: pixel(area.2 + more) + 2, y1: pixel(area.3 + more) + 2 };
        self.each(part, |px, py| {
            let off = off(px, py, area, radius);
            (colour, cover(half.map_or(off, |half| off.abs() - half)))
        });
    }
}

/// The land behind all windows: WolfOS's own steppe at night, or by day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scenery {
    /// The sky above and at the horizon.
    pub sky: (u32, u32),
    /// The light over the horizon, and the moon's or the sun's.
    pub glow: u32,
    pub moon: u32,
    /// The ridges, the farthest first.
    pub ridges: [u32; 3],
    pub stars: bool,
}

/// A line of hills: how high it is at `x`, of 1024ths, smooth between its
/// tops, which `seed` places.
fn hill(x: i64, step: i64, seed: u32) -> i64 {
    let top = |n: i64| i64::from((n as u32).wrapping_add(seed).wrapping_mul(0x9e37_79b9).rotate_left(13).wrapping_mul(0x85eb_ca6b) >> 22);
    let (n, part) = (x.div_euclid(step), x.rem_euclid(step) * 1024 / step);
    // Flat at both ends, so that no corner shows.
    let smooth = part * part / 1024 * (3 * 1024 - 2 * part) / 1024;
    top(n) + (top(n + 1) - top(n)) * smooth / 1024
}

impl Painter<'_, '_> {
    /// Draw the land in the `width` x `height` units entered.
    pub fn scenery(&mut self, width: u32, height: u32, land: &Scenery) {
        let whole = self.part(0, 0, width, height);
        let (left, top, right, bottom) = Self::fine_area(whole);
        let (wide, tall) = ((right - left).max(1), (bottom - top).max(1));
        // Everything is as large as the screen is high, so that a wide one
        // shows more of the same land.
        let moon = (left + wide * 78 / 100, top + tall * 20 / 100, tall * 9 / 200);
        let clip = whole.within(self.clip);
        for column in clip.x0..clip.x1 {
            let x = (i64::from(column) * ONE + ONE / 2 - left) * 4096 / tall;
            let rise = |step: i64, seed, low: i64, high: i64| top + tall - tall * (low * 1024 + high * hill(x, step, seed)) / (1000 * 1024);
            let ridges = [
                rise(610, 3, 300, 130) - tall * hill(x, 170, 91) / (1024 * 60),
                rise(890, 40, 190, 130) - tall * hill(x, 230, 17) / (1024 * 70),
                rise(1400, 77, 70, 110),
            ];
            let light = top + tall * (300 + 120 * hill(x, 1700, 9) / 1024) / 1000;
            let part = Span { x0: column, x1: column + 1, ..clip };
            self.each(part, |px, py| {
                // Behind the nearest ridge that hides all, nothing is worked
                // out: most of the land is painted by itself.
                let first = ridges.iter().rposition(|&ridge| py >= ridge + ONE).unwrap_or(0);
                let hills = |mut colour: u32| {
                    for (&ridge, ground) in ridges.iter().zip(land.ridges).skip(first) {
                        if py + ONE <= ridge {
                            continue;
                        }
                        // Its foot fades into the mist before the next one.
                        let mist = ((py - ridge).max(0) * 255 / (tall / 3)).min(70) as u32;
                        colour = between(colour, between(ground, land.sky.1, mist), cover(ridge - py));
                    }
                    (colour | 0xff00_0000, 255)
                };
                if py >= ridges[first] + ONE {
                    return hills(land.sky.1);
                }
                let down = ((py - top) * 4 * 255 / tall / 3).clamp(0, 255) as u32;
                let mut colour = between(land.sky.0, land.sky.1, down);
                // A curtain of light, sharp below and soft above.
                let from = py - light;
                let reach = if from > 0 { tall / 9 } else { tall / 4 };
                if from.abs() < reach {
                    let near = (reach - from.abs()) * 255 / reach;
                    colour = between(colour, land.glow | 0xff00_0000, (near * near / 255) as u32 * (land.glow >> 24) / 255);
                }
                if land.stars && py < light {
                    // One in some of the squares of the sky.
                    let side = tall / 40;
                    let (across, along) = ((px - left).div_euclid(side), (py - top).div_euclid(side));
                    let dice = ((across * 7919 + along * 104_729) as u32).wrapping_mul(0x9e37_79b9).rotate_left(11).wrapping_mul(0xc2b2_ae35);
                    if dice >> 29 == 0 {
                        let place = |bits: u32| side / 8 + i64::from(bits & 0xff) * side * 3 / 4 / 256;
                        let (x, y) = (px - left - across * side - place(dice), py - top - along * side - place(dice >> 8));
                        let size = tall / 1400 + i64::from(dice >> 16 & 3) * tall / 4000;
                        colour = between(colour, land.moon | 0xff00_0000, cover(root(x * x + y * y) - size.max(ONE / 3)) * (90 + (dice >> 18 & 0x7f)) / 255);
                    }
                }
                let (mx, my) = (px - moon.0, py - moon.1);
                if mx.abs() < moon.2 * 3 && my.abs() < moon.2 * 3 {
                    let far = root(mx * mx + my * my) - moon.2;
                    let halo = (moon.2 * 2 - far.max(0)).max(0) * 255 / (moon.2 * 2);
                    colour = between(colour, land.moon | 0xff00_0000, (halo * halo / 255) as u32 * 40 / 255);
                    colour = between(colour, land.moon | 0xff00_0000, cover(far) * (land.moon >> 24) / 255);
                }
                hills(colour)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_viewport::{Area, Viewport};
    use crate::paint::{Glyphs, Map, POOL, SAMPLES, SLOTS};

    const GROUND: u32 = 0xff20_3040;
    const INK: u32 = 0xffff_ffff;

    /// What `draw` makes of a `width` x `height` screen at `percent`,
    /// painted in tiles of `tile` pixels.
    fn drawn((width, height): (u32, u32), percent: u16, tile: (u32, u32), draw: impl Fn(&mut Painter<'_, '_>)) -> Vec<u32> {
        let map = Map::new(Viewport::scaled((640 * u32::from(percent) / 100).into(), (480 * u32::from(percent) / 100).into(), percent).unwrap(), 0, 0);
        let (mut slots, mut samples, mut pool) = (vec![None; SLOTS], vec![0; SAMPLES], vec![0; POOL]);
        let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
        let mut all = vec![0; (width * height) as usize];
        for y in (0..height).step_by(tile.1 as usize) {
            for x in (0..width).step_by(tile.0 as usize) {
                let area = Area { x, y, width: tile.0.min(width - x), height: tile.1.min(height - y) };
                let mut pixels = vec![0; (area.width * area.height) as usize];
                let mut painter = Painter::new(&mut pixels, map, area, &mut glyphs).unwrap();
                painter.clear(GROUND);
                painter.enter(0, 0, 640, 480);
                draw(&mut painter);
                for (row, line) in pixels.chunks(area.width as usize).enumerate() {
                    all[((y + row as u32) * width + x) as usize..][..line.len()].copy_from_slice(line);
                }
            }
        }
        all
    }

    const LAND: Scenery = Scenery { sky: (0xff0b_1020, 0xff2a_3350), glow: 0x8040_c0a0, moon: 0xffff_e0b0, ridges: [0xff20_2a40, 0xff18_2032, 0xff10_1622], stars: true };

    #[test]
    fn tiles_make_the_same_picture_as_the_whole() {
        for percent in [100, 150, 200] {
            let draw = |p: &mut Painter<'_, '_>| {
                p.scenery(640, 480, &LAND);
                p.shadow(20, 20, 80, 50, 8, (14, 4, 0xa000_0000));
                p.fade(20, 20, 80, 50, 8, (0xff30_4050, 0xc010_2030));
                p.ring(20, 20, 80, 50, 8, (2, INK));
                p.sweep(25, 40, 60, 2, (INK, 0));
                p.stroke((400, 400), (900, 720), 24, 0x80ff_8040);
                p.boxed(((300, 900), (500, 300)), 60, Some(20), INK);
            };
            assert_eq!(drawn((200, 160), percent, (200, 160), draw), drawn((200, 160), percent, (37, 23), draw), "{percent}");
        }
    }

    #[test]
    fn corners_are_round_and_smooth_and_the_rest_is_filled() {
        let p = drawn((60, 40), 100, (60, 40), |p| p.round(10, 10, 40, 20, 8, INK));
        let at = |x: usize, y: usize| p[y * 60 + x];
        assert_eq!((at(10, 10), at(49, 10), at(10, 29), at(49, 29)), (GROUND, GROUND, GROUND, GROUND));
        assert_eq!((at(30, 10), at(10, 20), at(49, 20), at(30, 29), at(30, 20)), (INK, INK, INK, INK, INK));
        assert!((10..18).any(|x| at(x, 10) != INK && at(x, 10) != GROUND));
        // The same from every side.
        for y in 10..30 {
            for x in 10..50 {
                assert_eq!(at(x, y), at(59 - x, y));
                assert_eq!(at(x, y), at(x, 39 - y));
            }
        }
        // Without a radius it is the plain part.
        let square = drawn((60, 40), 100, (60, 40), |p| p.round(10, 10, 40, 20, 0, INK));
        assert_eq!(square, drawn((60, 40), 100, (60, 40), |p| p.fill(10, 10, 40, 20, INK)));
    }

    #[test]
    fn an_edge_is_a_line_inside_its_shape() {
        for radius in [0, 6, 100] {
            let p = drawn((60, 40), 100, (60, 40), |p| p.round_edge(10, 10, 40, 20, radius, INK));
            let at = |x: usize, y: usize| p[y * 60 + x];
            assert_eq!((at(30, 10), at(30, 11), at(30, 29), at(30, 28), at(30, 9)), (INK, GROUND, INK, GROUND, GROUND), "{radius}");
            assert_eq!(at(30, 20), GROUND);
        }
    }

    #[test]
    fn signs_are_drawn_within_their_side_at_every_scale() {
        use crate::icons::Icon;
        for percent in [100, 125, 200] {
            for icon in [Icon::Wolf, Icon::Files, Icon::Settings, Icon::Search] {
                let p = drawn((160, 160), percent, (160, 160), |p| icon.draw(p, (20, 20), 20, (INK, 0xffff_0000)));
                let scaled = |v: u32| (v * u32::from(percent) / 100) as usize;
                let any = |light: fn([u8; 4]) -> bool| p.iter().any(|&pixel| light(pixel.to_be_bytes()));
                assert!(any(|[_, _, g, b]| g.min(b) > 150) && any(|[_, r, g, _]| r > 150 && g < 80), "{icon:?} {percent}");
                for (n, _) in p.iter().enumerate().filter(|&(_, &pixel)| pixel != GROUND) {
                    let (x, y) = (n % 160, n / 160);
                    assert!((scaled(20)..=scaled(40)).contains(&x) && (scaled(20)..=scaled(40)).contains(&y), "{icon:?} {percent} {x} {y}");
                }
            }
        }
    }

    #[test]
    fn a_shadow_fades_out_and_leaves_the_middle_alone() {
        let p = drawn((100, 100), 100, (100, 100), |p| p.shadow(30, 30, 40, 40, 6, (12, 3, 0xff00_0000)));
        let light = |x: usize, y: usize| p[y * 100 + x] & 0xff;
        assert_eq!(p[50 * 100 + 50], GROUND);
        assert!(light(71, 50) < light(75, 50) && light(75, 50) < light(80, 50));
        assert_eq!((light(84, 50), light(50, 10)), (GROUND & 0xff, GROUND & 0xff));
        // Lower than the window, so darker below than above.
        assert!(light(50, 74) < light(50, 25));
    }

    #[test]
    fn a_window_with_round_corners_hides_only_what_is_not_under_them() {
        let map = Map::new(Viewport::scaled(640, 480, 100).unwrap(), 0, 0);
        let (mut slots, mut samples, mut pool) = (vec![None; SLOTS], vec![0; SAMPLES], vec![0; POOL]);
        let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
        let mut pixels = vec![0; 100];
        let mut covers = |x, y, radius| {
            Painter::new(&mut pixels, map, Area { x, y, width: 10, height: 10 }, &mut glyphs).unwrap().covers_round(100, 100, 200, 100, radius)
        };
        assert_eq!(covers(100, 100, 8), Covers::Some);
        assert_eq!(covers(100, 100, 0), Covers::All);
        assert_eq!(covers(100, 120, 8), Covers::All);
        assert_eq!(covers(150, 100, 8), Covers::All);
        assert_eq!(covers(290, 190, 8), Covers::Some);
        assert_eq!(covers(10, 10, 8), Covers::Nothing);
    }

    #[test]
    fn the_land_has_a_sky_hills_and_a_moon() {
        let p = drawn((640, 480), 100, (128, 64), |p| p.scenery(640, 480, &LAND));
        assert!(p.iter().all(|&pixel| pixel >> 24 == 0xff));
        let light = |x: usize, y: usize| (p[y * 640 + x].to_be_bytes()[1..]).iter().map(|&v| u32::from(v)).sum::<u32>();
        // The moon is the brightest, the nearest hill about the darkest.
        assert!(light(499, 96) > 600);
        assert!((0..640).all(|x| light(x, 479) < light(499, 96) / 3));
        // The nearest hills are not a straight line, and have no steps.
        let near = Scenery { sky: (0xffff_ffff, 0xffff_ffff), glow: 0, moon: 0, ridges: [0xffff_ffff, 0xffff_ffff, 0xff00_0000], stars: false };
        let p = drawn((640, 480), 100, (128, 64), |p| p.scenery(640, 480, &near));
        let tops: Vec<_> = (0..640).map(|x| (0..480).find(|&y| p[y * 640 + x] & 0xff < 128).unwrap()).collect();
        assert!(tops.iter().max().unwrap() - tops.iter().min().unwrap() > 15, "{tops:?}");
        assert!(tops.windows(2).all(|w| w[0].abs_diff(w[1]) <= 2), "{tops:?}");
    }
}
