//! The magnifier (ADR-0460): how much larger a screen shows the desktop, and
//! which part of it, so that what is used stays in view.

use crate::display_viewport::{Area, Viewport};

/// How large, in percent of the screen's own scale; the first is off.
pub const ZOOMS: [u16; 7] = [100, 150, 200, 300, 400, 600, 800];

/// Where it shows the desktop larger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    /// On all of the screen.
    #[default]
    Screen,
    /// In a glass that goes along with what is used.
    Glass,
    /// In a strip along the screen's upper edge, or the lower one while what
    /// is used is up there.
    Strip,
}

pub const LOOKS: [(Look, &str); 3] = [(Look::Screen, "screen"), (Look::Glass, "lens"), (Look::Strip, "strip")];

impl Look {
    pub fn name(self) -> &'static str {
        LOOKS[self as usize].1
    }

    pub fn find(name: &[u8]) -> Option<Self> {
        LOOKS.iter().find(|(_, own)| own.as_bytes() == name).map(|&(look, _)| look)
    }

    pub fn step(self, step: i8) -> Self {
        LOOKS[(self as isize + isize::from(step)).rem_euclid(LOOKS.len() as isize) as usize].0
    }
}

/// The size `step` places after `zoom`, no further than the first and last.
pub fn next(zoom: u16, step: i8) -> u16 {
    let at = ZOOMS.iter().position(|&z| z == zoom).unwrap_or(0) as isize + isize::from(step);
    ZOOMS[at.clamp(0, ZOOMS.len() as isize - 1) as usize]
}

/// Where the part shown begins, along one side: of `all` (its start and its
/// length) `shown` units are, from `from` on until now, and `wanted` (its
/// start and its end) is to be among them, away from the edges. It moves only
/// when it has to, and then some way further, so that it rests meanwhile.
pub fn follow(from: i32, shown: u32, (start, length): (i32, u32), wanted: (i32, i32)) -> i32 {
    let shown = shown.min(length) as i32;
    let last = start + length as i32 - shown;
    let from = from.clamp(start, last);
    let (margin, further) = (shown / 6, shown / 8);
    let (before, after) = (wanted.0 - margin, wanted.1 + margin - shown);
    let to = if after > before {
        // Longer than there is room for: its beginning.
        if from < before || from > wanted.0 { before } else { from }
    } else if from > before {
        (before - further).max(after)
    } else if from < after {
        (after + further).min(before)
    } else {
        from
    };
    to.clamp(start, last)
}

/// A part of the screen that shows a part of the canvas larger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glass {
    /// The screen's pixels it covers.
    pub area: Area,
    /// How it shows the canvas, from this unit on.
    pub view: Viewport,
    pub left: i32,
    pub top: i32,
}

/// How thick its edge is, in pixels.
pub fn rim(percent: u16) -> u32 {
    u32::from(percent / 50).clamp(2, 8)
}

/// The glass for a screen that shows the canvas from `corner` on as `view`
/// says, larger by `zoom`, with `spot` (left, top, right, bottom, in the
/// canvas's units) in it. None where all of the screen is magnified, or
/// nothing is.
pub fn glass(look: Look, view: Viewport, corner: (i32, i32), zoom: u16, spot: (i32, i32, i32, i32), before: Option<Glass>) -> Option<Glass> {
    let large = view.magnified(zoom);
    let (Area { width, height, .. }, canvas) = (view.physical(), view.logical_size());
    if large == view {
        return None;
    }
    let first = |pixels: u32| pixels.max(1);
    match look {
        Look::Screen => None,
        Look::Glass => {
            let view_of = large.part(first(width / 2), first(height * 2 / 5));
            let shown = view_of.logical_size();
            // What is under the glass's middle is what is in it; at an edge
            // it stays on the screen and shows what is under that part.
            let one = |from: i32, to: i32, corner: i32, pixels: u32, size: u32, shown: u32, all: u32| {
                let point = from + (to - 1 - from).clamp(0, shown as i32 / 2);
                let at = view.pixel(point - corner).clamp(0, pixels as i32 - 1);
                let start = (at - size as i32 / 2).clamp(0, (pixels - size) as i32);
                let left = (point - large.unit(at - start)).clamp(corner, corner + all.saturating_sub(shown) as i32);
                (start as u32, left)
            };
            let Area { width: w, height: h, .. } = view_of.physical();
            let (x, left) = one(spot.0, spot.2, corner.0, width, w, shown.0, canvas.0);
            let (y, top) = one(spot.1, spot.3, corner.1, height, h, shown.1, canvas.1);
            Some(Glass { area: Area { x, y, width: w, height: h }, view: view_of, left, top })
        }
        Look::Strip => {
            let h = first(height / 3);
            let view_of = large.part(width, h);
            let shown = view_of.logical_size();
            let (from, to) = (view.pixel(spot.1 - corner.1), view.pixel(spot.3 - corner.1));
            let low = height - h;
            let hides = |y: u32| from < (y + h) as i32 && to > y as i32;
            let y = match before.map_or(0, |glass| if glass.area.y == 0 { 0 } else { low }) {
                y if !hides(y) => y,
                0 if !hides(low) => low,
                _ => 0,
            };
            let from = before.map_or((spot.0 - shown.0 as i32 / 2, spot.1 - shown.1 as i32 / 2), |glass| (glass.left, glass.top));
            Some(Glass {
                area: Area { x: 0, y, width, height: h },
                view: view_of,
                left: follow(from.0, shown.0, (corner.0, canvas.0), (spot.0, spot.2)),
                top: follow(from.1, shown.1, (corner.1, canvas.1), (spot.1, spot.3)),
            })
        }
    }
}

/// `area` without what `hole` covers: up to four pieces, none over another.
pub fn without(area: Area, hole: Option<Area>) -> impl Iterator<Item = Area> {
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    let hole = hole.unwrap_or(Area { x: right, y: bottom, width: 0, height: 0 });
    let (x0, x1) = (hole.x.clamp(area.x, right), (hole.x + hole.width).clamp(area.x, right));
    let (y0, y1) = (hole.y.clamp(area.y, bottom), (hole.y + hole.height).clamp(area.y, bottom));
    [(area.x, area.y, right, y0), (area.x, y0, x0, y1), (x1, y0, right, y1), (area.x, y1, right, bottom)]
        .into_iter()
        .filter(|&(x0, y0, x1, y1)| x0 < x1 && y0 < y1)
        .map(|(x0, y0, x1, y1)| Area { x: x0, y: y0, width: x1 - x0, height: y1 - y0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREENS: [(u32, u32, u16); 7] = [
        (640, 480, 100), (1280, 800, 125), (1920, 1080, 75), (1920, 1080, 150), (2160, 3840, 200), (3840, 2160, 400), (7680, 4320, 300),
    ];

    #[test]
    fn what_is_used_is_in_the_glass_at_its_place() {
        for (w, h, percent) in SCREENS {
            let view = Viewport::scaled(w.into(), h.into(), percent).unwrap();
            let (cw, ch) = view.logical_size();
            for zoom in ZOOMS {
                for corner in [(0, 0), (1280, -90)] {
                    for n in 0..=40 {
                        let at = (corner.0 + (cw as i32 - 1) * n / 40, corner.1 + (ch as i32 - 1) * (n * 7 % 41) / 40);
                        let spot = (at.0, at.1, at.0 + 1, at.1 + 1);
                        let Some(g) = glass(Look::Glass, view, corner, zoom, spot, None) else {
                            assert!(zoom == 100 || view.magnified(zoom) == view);
                            continue;
                        };
                        assert!(g.area.x + g.area.width <= w && g.area.y + g.area.height <= h);
                        let (sw, sh) = g.view.logical_size();
                        assert!(g.left >= corner.0 && g.top >= corner.1 && g.left + sw as i32 <= corner.0 + cw as i32 && g.top + sh as i32 <= corner.1 + ch as i32, "{g:?}");
                        // It is seen where it is, to about one unit.
                        let off = |seen: i32, start: u32, real: i32| (seen + start as i32 - real).abs();
                        let unit = 2 * i32::from(g.view.percent()) / 100 + 2;
                        assert!(off(g.view.pixel(at.0 - g.left), g.area.x, view.pixel(at.0 - corner.0)) <= unit, "{g:?} {at:?}");
                        assert!(off(g.view.pixel(at.1 - g.top), g.area.y, view.pixel(at.1 - corner.1)) <= unit, "{g:?} {at:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_strip_never_hides_what_it_shows() {
        for (w, h, percent) in SCREENS {
            let view = Viewport::scaled(w.into(), h.into(), percent).unwrap();
            let (cw, ch) = view.logical_size();
            let mut before = None;
            let mut moves = 0;
            for y in (0..ch as i32 - 14).chain((0..ch as i32 - 14).rev()) {
                let spot = (y % cw as i32, y, y % cw as i32 + 7, y + 14);
                let g = glass(Look::Strip, view, (0, 0), 200, spot, before).unwrap();
                let (top, bottom) = (view.pixel(spot.1), view.pixel(spot.3));
                assert!(bottom <= g.area.y as i32 || top >= (g.area.y + g.area.height) as i32, "{g:?} {spot:?}");
                let (sw, sh) = g.view.logical_size();
                assert!(g.left <= spot.0 && spot.0 < g.left + sw as i32 && g.top <= spot.1 && spot.3 <= g.top + sh as i32);
                moves += usize::from(before.is_some_and(|b| b.area != g.area));
                before = Some(g);
            }
            assert_eq!(moves, 2, "it changes its edge only when it must");
        }
        assert_eq!(glass(Look::Screen, Viewport::scaled(800, 600, 100).unwrap(), (0, 0), 300, (0, 0, 1, 1), None), None);
    }

    #[test]
    fn what_is_around_a_glass_is_painted_once() {
        let area = Area { x: 2, y: 3, width: 7, height: 6 };
        for x in 0..11 {
            for y in 0..11 {
                for (width, height) in [(0, 0), (1, 1), (4, 2), (12, 3), (12, 12)] {
                    let hole = Area { x, y, width, height };
                    let within = |a: &Area, x: u32, y: u32| (a.x..a.x + a.width).contains(&x) && (a.y..a.y + a.height).contains(&y);
                    let pieces: Vec<Area> = without(area, Some(hole)).collect();
                    for px in 0..24 {
                        for py in 0..24 {
                            let want = within(&area, px, py) && !within(&hole, px, py);
                            assert_eq!(pieces.iter().filter(|a| within(a, px, py)).count(), usize::from(want), "{hole:?} {px},{py}");
                        }
                    }
                }
            }
        }
        assert_eq!(without(area, None).collect::<Vec<_>>(), [area]);
    }

    #[test]
    fn sizes_go_up_and_down_and_stop() {
        let up: Vec<u16> = core::iter::successors(Some(100), |&z| Some(next(z, 1)).filter(|&n| n != z)).collect();
        assert_eq!(up, ZOOMS);
        assert_eq!((next(100, -1), next(800, 1), next(300, -1), next(7, 1)), (100, 800, 200, 150));
    }

    #[test]
    fn what_is_wanted_is_always_in_view() {
        for shown in [80, 160, 320, 640, 1280] {
            for all in [(0, 1280), (800, 1280), (-300, 2000)] {
                let end = all.0 + all.1 as i32;
                let mut from = all.0;
                let mut moves = 0;
                // There and back again, one unit at a time.
                let there = all.0..end;
                for at in there.clone().chain(there.rev()) {
                    let to = follow(from, shown, all, (at, at + 1));
                    assert!((to..to + shown as i32).contains(&at), "{at} not in {to}+{shown}");
                    assert!(to >= all.0 && to + shown as i32 <= end.max(all.0 + shown as i32), "{to}");
                    // Between the edges with room around it.
                    if to != all.0 && to + shown as i32 != end {
                        assert!(at - to >= shown as i32 / 6 && to + shown as i32 - at > shown as i32 / 6, "{at} in {to}");
                    }
                    assert_eq!(follow(to, shown, all, (at, at + 1)), to, "it rests");
                    moves += usize::from(to != from);
                    from = to;
                }
                assert!(moves <= 2 * all.1 as usize / (shown as usize / 8) + 2, "{moves}");
            }
        }
    }

    #[test]
    fn a_line_longer_than_the_view_shows_its_beginning() {
        let all = (0, 1000);
        let to = follow(500, 100, all, (200, 700));
        assert!(to <= 200 && to + 100 > 200, "{to}");
        assert_eq!(follow(to, 100, all, (200, 700)), to);
        assert_eq!(follow(40, 2000, all, (900, 901)), 0, "all of it fits");
    }
}
